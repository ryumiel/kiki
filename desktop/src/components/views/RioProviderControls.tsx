import { useEffect, useState } from "react";
import * as processApi from "../../core/processApi";

const voiceLabels: Record<processApi.RioVoiceStatus["state"], string> = {
  starting: "Starting…",
  waiting_for_audio: "Waiting for the runtime audio connection…",
  ready: "Ready for PTT",
  openai_auth_required:
    "Check the OpenAI auth file path and permissions, then apply the corrected path or restart Rio.",
  grok_key_required: "Set the xAI API key in Settings, then restart Rio.",
  provider_unavailable:
    "Voice connection failed. Check provider access and restart Rio.",
  process_exited: "Rio stopped reporting readiness. Restart Rio to try again.",
};

interface Props {
  status?: processApi.ProcessStatus;
}

export function RioProviderControls({ status }: Props) {
  const [saved, setSaved] = useState<processApi.RioPreferences | null>(null);
  const [draft, setDraft] = useState<processApi.RioProvider>("grok");
  const [authPath, setAuthPath] = useState("");
  const [busy, setBusy] = useState(false);
  const [retiredLaunches, setRetiredLaunches] = useState<ReadonlySet<string>>(
    new Set(),
  );
  const [error, setError] = useState<string>();

  useEffect(() => {
    let cancelled = false;
    processApi.getRioPreferences().then(
      (preferences) => {
        if (cancelled || !preferences) return;
        setSaved(preferences);
        setDraft(preferences.provider);
        setAuthPath(preferences.openai_auth_path ?? "");
      },
      () => {
        if (!cancelled) setError("Rio preferences could not be loaded.");
      },
    );
    return () => {
      cancelled = true;
    };
  }, []);

  async function changeProvider(restart: boolean) {
    if (!saved) return;
    const previousPreferences = saved;
    setBusy(true);
    setError(undefined);
    const willRestart =
      restart || draft !== saved.provider || draft === "openai";
    const retiringLaunch = willRestart ? status?.rio_voice?.launch : undefined;
    if (retiringLaunch)
      setRetiredLaunches((previous) => new Set(previous).add(retiringLaunch));
    function restoreLaunchIfUnchanged(current: processApi.RioPreferences) {
      if (
        restart ||
        !retiringLaunch ||
        current.provider !== previousPreferences.provider ||
        current.openai_auth_path !== previousPreferences.openai_auth_path
      )
        return;
      setRetiredLaunches((previous) => {
        const next = new Set(previous);
        next.delete(retiringLaunch);
        return next;
      });
    }
    try {
      if (restart) await processApi.restartRio();
      else {
        const next = {
          provider: draft,
          openai_auth_path: authPath.trim() || null,
        };
        const applied = await processApi.applyRioPreferences(next);
        setSaved(applied);
        setAuthPath(applied.openai_auth_path ?? "");
        restoreLaunchIfUnchanged(applied);
      }
    } catch (failure) {
      setError(
        failure instanceof Error ? failure.message : "Rio operation failed.",
      );
      // Saving the selection and launching Rio have separate failure points.
      const current = await processApi.getRioPreferences().catch(() => null);
      if (current) {
        setSaved(current);
        restoreLaunchIfUnchanged(current);
      }
    } finally {
      setBusy(false);
    }
  }

  if (!saved) return error ? <p role="alert">{error}</p> : null;
  const selected = saved.provider;
  const dirty =
    draft !== selected || (authPath.trim() || null) !== saved.openai_auth_path;
  const voice = status?.rio_voice;
  const state =
    voice?.provider === selected && !retiredLaunches.has(voice.launch)
      ? voice.state
      : undefined;
  const active = status?.state === "Running" || status?.state === "Starting";
  const label = selected === "grok" ? "Grok" : "OpenAI";
  let statusLabel = active ? voiceLabels.starting : "Stopped";
  if (state) statusLabel = voiceLabels[state];
  if (busy) statusLabel = "Applying…";
  return (
    <div className="rio-provider-controls">
      <label>
        Voice provider{" "}
        <select
          value={draft}
          disabled={busy}
          onChange={(event) =>
            setDraft(event.target.value === "openai" ? "openai" : "grok")
          }
        >
          <option value="grok">Grok</option>
          <option value="openai">OpenAI</option>
        </select>
      </label>{" "}
      {draft === "openai" && (
        <label>
          OpenAI auth file{" "}
          <input
            type="text"
            value={authPath}
            placeholder="Default Codex auth file"
            disabled={busy}
            onChange={(event) => setAuthPath(event.target.value)}
          />
        </label>
      )}{" "}
      <button
        type="button"
        className="control-btn"
        disabled={busy || !dirty}
        onClick={() => void changeProvider(false)}
      >
        Apply
      </button>{" "}
      <button
        type="button"
        className="control-btn"
        disabled={busy || !active}
        onClick={() => void changeProvider(true)}
      >
        Restart Rio
      </button>
      <div role="status">
        {label} · {statusLabel}
      </div>
      {error && <p role="alert">{error}</p>}
    </div>
  );
}

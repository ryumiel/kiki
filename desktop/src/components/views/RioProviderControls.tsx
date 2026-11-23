import { useCallback, useEffect, useRef, useState } from "react";
import { create } from "zustand";
import type { XaiSettings } from "../../contracts/XaiSettings";
import type { RioPreferences } from "../../core/processApi";
import * as processApi from "../../core/processApi";
import { useConnectivityStore } from "../../stores/connectivityStore";
import { useUiStore } from "../../stores/uiStore";
import { useSettingsNavigation } from "../settings/SettingsNavigation";

const labels = { grok: "Grok (xAI)", openai: "OpenAI" };
const readiness = {
  starting: "Starting…",
  waiting_for_audio: "Waiting for runtime audio",
  ready: "Ready for PTT",
  openai_auth_required: "Check the OpenAI auth file path and permissions.",
  grok_key_required: "Grok API key required.",
  provider_unavailable: "Provider unavailable.",
  process_exited: "Rio exited.",
};
const useRetiredLaunch = create<{ launches: ReadonlySet<string> }>(() => ({
  launches: new Set(),
}));

export function RioProviderStatus({
  configure = false,
}: {
  configure?: boolean;
}) {
  const status = useConnectivityStore((s) =>
    s.processStatus.find((p) => p.name === "Rio"),
  );
  const retired = useRetiredLaunch((s) => s.launches);
  const navigation = useSettingsNavigation();
  const voice = status?.rio_voice;
  const active =
    status?.state === "Running" && voice && voice.state !== "process_exited";
  return (
    <>
      <p role="status">
        {active
          ? labels[voice.provider] +
            " · " +
            (retired.has(voice.launch)
              ? "Readiness for the saved settings is unconfirmed"
              : readiness[voice.state])
          : voice?.state === "process_exited"
            ? readiness.process_exited
            : status?.state === "Stopped"
              ? "Rio stopped"
              : "Running provider unknown"}
      </p>
      {configure && navigation?.ProviderControls && (
        <button
          type="button"
          onClick={() => {
            useUiStore.getState().setSettingsScrollTarget(null);
            navigation.select("AI provider");
            useUiStore.getState().setActiveTab("settings");
          }}
        >
          Configure AI provider
        </button>
      )}
    </>
  );
}

export function RioProviderControls({
  xai,
  saveXai,
  credential,
}: {
  xai: XaiSettings;
  saveXai: (next: XaiSettings) => Promise<boolean>;
  credential: React.ReactNode;
}) {
  const [saved, setSaved] = useState<RioPreferences | null>(null);
  const [provider, setProvider] = useState<RioPreferences["provider"]>("grok");
  const [auth, setAuth] = useState("");
  const [grok, setGrok] = useState(xai);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const mounted = useRef(false);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  const selector = useRef<HTMLSelectElement>(null);
  const available = saved !== null;
  const visible = useSettingsNavigation()?.section === "AI provider";
  useEffect(() => {
    if (available && visible) selector.current?.focus();
  }, [available, visible]);
  const status = useConnectivityStore((s) =>
    s.processStatus.find((p) => p.name === "Rio"),
  );
  const running =
    status?.state === "Running" && status.rio_voice?.state !== "process_exited";
  const adopt = useCallback((prefs: RioPreferences) => {
    setSaved(prefs);
    setProvider(prefs.provider);
    setAuth(prefs.openai_auth_path ?? "");
  }, []);
  const readSaved = useCallback(async () => {
    const prefs = await processApi.getRioPreferences().catch(() => null);
    if (!mounted.current) return;
    if (prefs) adopt(prefs);
    else setError("Provider preferences unavailable.");
  }, [adopt]);
  useEffect(() => {
    void readSaved();
  }, [readSaved]);
  const pending: string[] = [];
  if (saved && saved.provider !== provider)
    pending.push("Provider: " + labels[provider]);
  const path =
    provider === "openai"
      ? auth.trim() || null
      : (saved?.openai_auth_path ?? null);
  if (provider === "openai" && saved && path !== saved.openai_auth_path)
    pending.push("OpenAI auth path: " + (path ?? "Windows default"));
  const grokChanged =
    provider === "grok" &&
    (["model", "voice", "reasoning_effort"] as const).some(
      (k) => xai[k] !== grok[k],
    );
  if (grokChanged) {
    if (grok.model !== xai.model)
      pending.push("Grok model: " + (grok.model ?? "grok-voice-3.0"));
    if (grok.voice !== xai.voice)
      pending.push("Grok voice: " + (grok.voice ?? "Sal"));
    if (grok.reasoning_effort !== xai.reasoning_effort)
      pending.push("Grok reasoning effort: " + grok.reasoning_effort);
  }
  async function apply() {
    if (!saved || busy || !pending.length) return;
    setBusy(true);
    setError("");
    const retiring = running ? status?.rio_voice?.launch : undefined;
    const newlyRetired =
      retiring && !useRetiredLaunch.getState().launches.has(retiring)
        ? retiring
        : undefined;
    const restoreUnchangedLaunch = (current: RioPreferences) => {
      if (
        !newlyRetired ||
        current.provider !== saved.provider ||
        current.openai_auth_path !== saved.openai_auth_path
      )
        return;
      useRetiredLaunch.setState((s) => {
        const launches = new Set(s.launches);
        launches.delete(newlyRetired);
        return { launches };
      });
    };
    try {
      if (newlyRetired)
        useRetiredLaunch.setState((s) => ({
          launches: new Set(s.launches).add(newlyRetired),
        }));
      const hint = grokChanged && (await saveXai(grok));
      if (!mounted.current) return;
      const current = await processApi.applyRioPreferences(
        { provider, openai_auth_path: path },
        hint,
      );
      if (!hint) restoreUnchangedLaunch(current);
      setSaved(current);
      if (provider === "openai") setAuth(current.openai_auth_path ?? "");
    } catch {
      setSaved(null);
      setError(
        "Apply did not complete. Check the saved settings and observed Rio status before retrying.",
      );
      const current = await processApi.getRioPreferences().catch(() => null);
      if (current && mounted.current) {
        adopt(current);
        if (!grokChanged) restoreUnchangedLaunch(current);
      }
    } finally {
      const observed = await processApi.getProcessStatus().catch(() => null);
      if (
        observed &&
        useConnectivityStore
          .getState()
          .processStatus.find((p) => p.name === "Rio") === status
      )
        useConnectivityStore.getState().commitHydratedProcessStatus(observed);
      setBusy(false);
    }
  }
  return (
    <section className="panel">
      <RioProviderStatus />
      {error && (
        <div role="alert">
          {error}{" "}
          <button
            type="button"
            disabled={busy}
            onClick={() => {
              setError("");
              void readSaved();
            }}
          >
            Reload provider preferences
          </button>{" "}
          <button
            type="button"
            disabled={busy}
            onClick={() => useUiStore.getState().setActiveTab("dashboard")}
          >
            Open Rio service controls
          </button>
        </div>
      )}
      {saved && (
        <>
          <p>Saved provider · {labels[saved.provider]}</p>
          <label>
            AI provider{" "}
            <select
              ref={selector}
              value={provider}
              disabled={busy}
              onChange={(e) =>
                setProvider(e.target.value === "openai" ? "openai" : "grok")
              }
            >
              <option value="grok">Grok (xAI)</option>
              <option value="openai">OpenAI</option>
            </select>
          </label>
          {provider === "grok" ? (
            <>
              <fieldset disabled={busy}>
                <label>
                  Grok model{" "}
                  <input
                    value={grok.model ?? ""}
                    placeholder="grok-voice-3.0"
                    onChange={(e) =>
                      setGrok({ ...grok, model: e.target.value || null })
                    }
                  />
                </label>
                <label>
                  Grok voice{" "}
                  <input
                    value={grok.voice ?? ""}
                    placeholder="Sal"
                    onChange={(e) =>
                      setGrok({ ...grok, voice: e.target.value || null })
                    }
                  />
                </label>
                <label>
                  Grok reasoning effort{" "}
                  <select
                    value={grok.reasoning_effort}
                    onChange={(e) =>
                      setGrok({ ...grok, reasoning_effort: e.target.value })
                    }
                  >
                    <option value="high">High</option>
                    <option value="none">None</option>
                  </select>
                </label>
              </fieldset>
              {credential}
            </>
          ) : (
            <>
              <p>
                Fixed Integration profile · gpt-realtime-2.1 · marin ·
                provider-default reasoning
              </p>
              <label>
                OpenAI auth file path{" "}
                <input
                  value={auth}
                  disabled={busy}
                  onChange={(e) => setAuth(e.target.value)}
                />
              </label>
              <p>
                Rio reads this file under the account running Rio. Clear the
                path to use %USERPROFILE%\.codex\auth.json.
              </p>
            </>
          )}
          {pending.length > 0 && (
            <p>Apply will commit: {pending.join(", ")}.</p>
          )}
          <button
            type="button"
            disabled={busy || !pending.length}
            onClick={() => void apply()}
          >
            {running ? "Apply and restart Rio" : "Apply provider settings"}
          </button>
        </>
      )}
    </section>
  );
}

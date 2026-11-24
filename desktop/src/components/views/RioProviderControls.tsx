import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { useStore } from "zustand";
import type { XaiSettings } from "../../contracts/XaiSettings";
import type { RioPreferences } from "../../core/processApi";
import * as processApi from "../../core/processApi";
import { useConnectivityStore } from "../../stores/connectivityStore";
import { useUiStore } from "../../stores/uiStore";
import {
  createProviderApplyStore,
  type GrokEdits,
  type ProviderApplyRecord,
  ProviderSaveUnchanged,
  useSettingsNavigation,
} from "../settings/SettingsNavigation";

const defaultProviderApply = createProviderApplyStore(() =>
  processApi.getProcessStatus(),
);
export function useRioController() {
  return useSettingsNavigation()?.providerApply ?? defaultProviderApply;
}

export async function runRioServiceAction(
  controller: ReturnType<typeof useRioController>,
  action: "start" | "restart",
) {
  const { operation, displayed } = controller.getState();
  const service =
    operation?.phase === "recovered" &&
    (action === "start" || displayed?.state === "Running")
      ? { ...operation, phase: "service" as const }
      : null;
  if (service) controller.setState({ operation: service });
  try {
    await (action === "restart"
      ? processApi.restartRio()
      : processApi.startRio());
  } catch (error) {
    if (service && controller.getState().operation === service)
      controller.setState({ operation });
    throw error;
  }
  if (service && controller.getState().operation === service)
    controller.setState({ operation: null });
}

// Input snapshots can be delayed. Both pages render the snapshot accepted by this owner.
export function useRioProcessFeed() {
  const controller = useRioController();
  useLayoutEffect(() => {
    const receive = (s: ReturnType<typeof useConnectivityStore.getState>) =>
      controller.getState().receive(s.processStatus);
    receive(useConnectivityStore.getState());
    return useConnectivityStore.subscribe(receive);
  }, [controller]);
}

const grokFields = ["model", "voice", "reasoning_effort"] as const;
// Rio negotiates its default and legacy alias as the same model.
function effectiveGrokModel(value: string | null) {
  const model = value?.trim();
  return !model || model === "grok-2-realtime" ? "grok-voice-3.0" : model;
}
function sameEffectiveGrok(a: XaiSettings, b: XaiSettings) {
  return (
    effectiveGrokModel(a.model) === effectiveGrokModel(b.model) &&
    (a.voice?.trim() || "Sal") === (b.voice?.trim() || "Sal") &&
    a.reasoning_effort === b.reasoning_effort
  );
}

function samePreferences(a: RioPreferences, b: RioPreferences) {
  return a.provider === b.provider && a.openai_auth_path === b.openai_auth_path;
}

const absolutePathMessage = "Enter an absolute path to the OpenAI auth file";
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

export function RioProviderStatus({
  configure = false,
}: {
  configure?: boolean;
}) {
  useRioProcessFeed();
  const navigation = useSettingsNavigation();
  const status = useStore(useRioController(), (s) => s.displayed);
  const voice = status?.rio_voice;
  const active =
    status?.state === "Running" && voice && voice.state !== "process_exited";
  return (
    <>
      <p role="status">
        {active
          ? labels[voice.provider] + " · " + readiness[voice.state]
          : voice?.state === "process_exited"
            ? readiness.process_exited
            : status?.state === "Stopped"
              ? "Rio stopped"
              : status?.state === "Running"
                ? "Rio running · Readiness unknown"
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
  reloadRequired,
  readRuntime,
  saveXai,
  onCredentialVisibility,
}: {
  xai: XaiSettings;
  reloadRequired: boolean;
  readRuntime: () => Promise<{ revision: string; xai: XaiSettings }>;
  saveXai: (next: XaiSettings) => Promise<string | null>;
  onCredentialVisibility: (visible: boolean) => void;
}) {
  const [saved, setSaved] = useState<RioPreferences | null>(null);
  const controller = useRioController();
  const {
    providerEdit,
    pathEdit,
    edits,
    operation,
    displayed: status,
  } = useStore(controller);
  const setProviderEdit = (edit?: typeof providerEdit) =>
    controller.setState({
      providerEdit: edit?.value === edit?.before ? undefined : edit,
    });
  const setPathEdit = (edit?: typeof pathEdit) =>
    controller.setState({
      pathEdit: edit?.value === edit?.before ? undefined : edit,
    });
  const setEdits = (update: (previous: GrokEdits) => GrokEdits) =>
    controller.setState((s) => ({ edits: update(s.edits) }));
  const provider = providerEdit?.value ?? saved?.provider ?? "grok";
  useLayoutEffect(() => {
    onCredentialVisibility(
      !saved || provider === "grok" || operation?.phase === "unread",
    );
  }, [saved, provider, operation?.phase, onCredentialVisibility]);
  const savedPath = saved?.openai_auth_path ?? "";
  const auth = pathEdit?.value ?? savedPath;
  const providerConflict =
    !!providerEdit &&
    providerEdit.before !== saved?.provider &&
    provider !== saved?.provider;
  const pathConflict =
    provider === "openai" &&
    operation?.phase !== "reset-unconfirmed" &&
    !!pathEdit &&
    pathEdit.before !== savedPath &&
    auth !== savedPath;
  useEffect(() => {
    if (!saved) return;
    const current = controller.getState();
    if (current.providerEdit?.value === saved.provider)
      controller.setState({ providerEdit: undefined });
    if (current.pathEdit?.value === (saved.openai_auth_path ?? ""))
      controller.setState({ pathEdit: undefined });
  }, [controller, saved]);
  useEffect(() => {
    const current = controller.getState().edits;
    const next = { ...current };
    for (const key of grokFields) {
      if (current[key]?.value === xai[key]) delete next[key];
    }
    if (Object.keys(next).length !== Object.keys(current).length)
      controller.setState({ edits: next });
  }, [controller, xai]);
  const grok = { ...xai };
  const conflicts: (keyof XaiSettings)[] = [];
  for (const key of grokFields) {
    const edit = edits[key];
    if (!edit || edit.value === xai[key]) continue;
    if (edit.before !== xai[key]) conflicts.push(key);
    if (key === "reasoning_effort") grok[key] = edit.value ?? xai[key];
    else grok[key] = edit.value;
  }
  function editField(key: keyof XaiSettings, value: string | null) {
    setEdits((previous) => {
      const next = { ...previous };
      if (value === xai[key]) delete next[key];
      else next[key] = { before: xai[key], value };
      return next;
    });
  }
  const navigation = useSettingsNavigation();
  const busy =
    operation?.phase === "applying" ||
    operation?.phase === "check" ||
    operation?.phase === "service";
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
  const visible = navigation?.section === "AI provider";
  const focusPending = useRef(true);
  useEffect(() => {
    if (!visible) focusPending.current = true;
    else if (focusPending.current && available && !busy && selector.current) {
      selector.current.focus();
      focusPending.current = false;
    }
  }, [available, visible, busy]);
  const running =
    status?.state === "Running" && status.rio_voice?.state !== "process_exited";
  const preferencesRead = useRef(0);
  const readSaved = useCallback(async () => {
    const read = ++preferencesRead.current;
    const attempt = controller.getState().operation;
    if (
      attempt?.phase === "recovered" ||
      attempt?.phase === "reset-unconfirmed"
    ) {
      controller.setState({ operation: { ...attempt, phase: "check" } });
      return;
    }
    if (attempt?.phase === "check" || attempt?.phase === "unread") return;
    const prefs = await processApi.getRioPreferences().catch(() => null);
    if (
      !mounted.current ||
      read !== preferencesRead.current ||
      controller.getState().operation !== attempt
    )
      return;
    if (prefs) {
      setSaved(prefs);
      setError("");
    } else setError("Provider preferences unavailable.");
  }, [controller]);
  useEffect(() => {
    const service = controller.getState().operation;
    const initialRead = readSaved();
    if (service?.phase !== "service") return;
    // A reopen read is discarded if its admitted service action settles first.
    const unsubscribe = controller.subscribe((next) => {
      if (next.operation === service) return;
      unsubscribe();
      void readSaved();
    });
    void initialRead.finally(unsubscribe);
    return unsubscribe;
  }, [controller, readSaved]);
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
    provider === "grok" && grokFields.some((k) => xai[k] !== grok[k]);
  const grokRestart = grokChanged && !sameEffectiveGrok(xai, grok);
  if (grokChanged) {
    if (grok.model !== xai.model)
      pending.push("Grok model: " + (grok.model ?? "grok-voice-3.0"));
    if (grok.voice !== xai.voice)
      pending.push("Grok voice: " + (grok.voice ?? "Sal"));
    if (grok.reasoning_effort !== xai.reasoning_effort)
      pending.push("Grok reasoning effort: " + grok.reasoning_effort);
  }
  const runtimeReader = useRef(readRuntime);
  runtimeReader.current = readRuntime;
  useEffect(() => {
    if (operation?.phase !== "check") return;
    let active = true;
    async function reconcile(attempt: ProviderApplyRecord) {
      const [runtime, prefs] = await Promise.all([
        runtimeReader.current().catch(() => null),
        processApi.getRioPreferences().catch(() => null),
      ]);
      if (!active || controller.getState().operation !== attempt) return;
      if (!runtime || !prefs) {
        controller.setState({ operation: { ...attempt, phase: "unread" } });
        return;
      }
      setSaved(prefs);
      const expectedGrok =
        attempt.preferences.provider === "grok"
          ? (attempt.grok ?? attempt.baseline?.grok)
          : null;
      const matchesGrok =
        attempt.baseline && attempt.grok
          ? grokFields.every((key) => attempt.grok?.[key] === runtime.xai[key])
          : !expectedGrok || sameEffectiveGrok(runtime.xai, expectedGrok);
      const matchesProvider = prefs.provider === attempt.preferences.provider;
      const reset =
        attempt.preferences.provider === "openai" &&
        attempt.preferences.openai_auth_path === null;
      const matchesPath =
        prefs.openai_auth_path === attempt.preferences.openai_auth_path ||
        (reset &&
          prefs.openai_auth_path ===
            controller.getState().acknowledgedDefaultPath);
      const baseline = attempt.baseline;
      const previous = attempt.settled
        ? attempt.settled.recovery
        : baseline?.recovery;
      const matchingRecovery =
        previous &&
        samePreferences(prefs, previous.preferences) &&
        (!previous.grok || sameEffectiveGrok(runtime.xai, previous.grok))
          ? previous
          : null;
      if (attempt.settled) {
        const { outcome } = attempt.settled;
        const recovery = matchingRecovery;
        setError(
          outcome === "invalid-path"
            ? absolutePathMessage
            : outcome === "rejected"
              ? "Apply was rejected. Saved settings reloaded. Review your draft."
              : "",
        );
        controller.setState({
          operation: recovery && { ...recovery, phase: "recovered" },
        });
      } else if (reset && !matchesPath) {
        setError("");
        controller.setState({
          operation: {
            ...attempt,
            phase: "reset-unconfirmed",
            baseline: baseline && { ...baseline, recovery: matchingRecovery },
          },
        });
      } else {
        if (reset && !controller.getState().pathEdit?.value.trim())
          controller.setState({ pathEdit: undefined });
        const savedForService = matchesProvider && matchesPath && matchesGrok;
        const sameEffective =
          baseline &&
          samePreferences(prefs, baseline.preferences) &&
          sameEffectiveGrok(runtime.xai, baseline.grok);
        let recovery = matchingRecovery;
        if (savedForService) {
          if (!sameEffective || recovery) {
            recovery = {
              preferences: prefs,
              grok: expectedGrok ?? null,
            };
          }
          setError(
            recovery
              ? "Saved settings match the requested values. Rio activation was not confirmed."
              : "",
          );
        } else {
          setError(
            "Current settings reloaded. Review the saved provider and your pending changes before using Rio service controls.",
          );
        }
        controller.setState({
          operation: recovery && { ...recovery, phase: "recovered" },
        });
      }
      void controller.getState().refresh();
    }
    void reconcile(operation);
    return () => {
      active = false;
    };
  }, [operation, controller]);

  async function apply() {
    if (
      !saved ||
      reloadRequired ||
      providerConflict ||
      pathConflict ||
      !pending.length ||
      (provider === "grok" && conflicts.length)
    )
      return;
    const currentOperation = controller.getState().operation;
    if (currentOperation && currentOperation.phase !== "recovered") return;
    const attempt: ProviderApplyRecord = {
      preferences: { provider, openai_auth_path: path },
      grok: grokChanged ? grok : null,
      phase: "applying",
      baseline: {
        preferences: saved,
        grok: xai,
        recovery: currentOperation && {
          preferences: currentOperation.preferences,
          grok: currentOperation.grok,
        },
      },
    };
    ++preferencesRead.current;
    controller.setState({ operation: attempt });
    setError("");
    try {
      if (
        provider === "openai" &&
        path &&
        (provider !== saved.provider || path !== saved.openai_auth_path)
      ) {
        // Tauri and the Rio preferences owner both use Rust Path::is_absolute.
        const absolute = await processApi.isAbsoluteRioPath(path).catch(() => {
          throw new ProviderSaveUnchanged("Auth path validation unavailable");
        });
        if (!absolute && mounted.current) {
          setError(absolutePathMessage);
          controller.setState({ operation: currentOperation });
          return;
        }
        if (!mounted.current) {
          controller.setState({
            operation: {
              ...attempt,
              phase: "check",
              settled: {
                outcome: absolute ? "rejected" : "invalid-path",
                recovery: currentOperation,
              },
            },
          });
          return;
        }
      }
      const changed = grokChanged ? await saveXai(grok) : null;
      if (!mounted.current) {
        controller.setState({ operation: { ...attempt, phase: "check" } });
        return;
      }
      const restartIfRunning = changed !== null && grokRestart;
      const current = await processApi.applyRioPreferences(
        attempt.preferences,
        restartIfRunning,
      );
      if (provider === "openai" && path === null)
        controller.setState({
          acknowledgedDefaultPath: current.openai_auth_path,
        });
      // An equivalent save retains any previously outstanding service action.
      const equivalent = !restartIfRunning && samePreferences(current, saved);
      const recovery =
        equivalent && currentOperation
          ? {
              preferences: current,
              grok: attempt.grok ?? currentOperation.grok,
            }
          : null;
      if (mounted.current) setSaved(current);
      controller.setState({
        operation: mounted.current
          ? recovery && { ...recovery, phase: "recovered" }
          : {
              ...attempt,
              phase: "check",
              settled: { outcome: "acknowledged", recovery },
            },
        providerEdit: undefined,
        ...(provider === "openai" && { pathEdit: undefined }),
        ...(grokChanged && { edits: {} }),
      });
    } catch (cause) {
      controller.setState({
        operation: {
          ...attempt,
          phase: "check",
          ...(cause instanceof ProviderSaveUnchanged && {
            settled: { outcome: "rejected", recovery: currentOperation },
          }),
        },
      });
    } finally {
      void controller.getState().refresh();
    }
  }
  async function recoverService() {
    const attempt = controller.getState().operation;
    if (attempt?.phase !== "recovered") return;
    const observed = controller.getState().displayed;
    const restart = status?.state === "Running";
    if (observed?.state !== (restart ? "Running" : "Stopped")) return;
    try {
      await runRioServiceAction(controller, restart ? "restart" : "start");
      if (mounted.current) setError("");
    } catch {
      if (mounted.current)
        setError(
          "Rio service action was not confirmed. Check the observed status before trying again.",
        );
    } finally {
      void controller.getState().refresh();
    }
  }
  const uncertainPath = provider === "openai" && saved?.provider === "openai";
  return (
    <section className="panel">
      <RioProviderStatus />
      {operation?.phase === "applying" && (
        <p role="status">Applying provider settings…</p>
      )}
      {operation?.phase === "check" && (
        <p role="status">Reading saved provider settings…</p>
      )}
      {operation?.phase === "service" && (
        <p role="status">Requesting Rio service action…</p>
      )}
      {((error && !busy) ||
        operation?.phase === "unread" ||
        operation?.phase === "reset-unconfirmed" ||
        operation?.phase === "recovered") && (
        <div role="alert">
          {operation?.phase === "unread"
            ? "Saved settings unavailable. Retry the read to check what was stored."
            : operation?.phase === "reset-unconfirmed"
              ? "The reset to the Windows default could not be confirmed. Saved OpenAI auth path: " +
                savedPath
              : error ||
                "Current saved settings reloaded. Rio activation was not confirmed."}{" "}
          {(operation?.phase === "unread" ||
            operation?.phase === "reset-unconfirmed") && (
            <button
              type="button"
              onClick={() =>
                controller.setState({
                  operation: { ...operation, phase: "check" },
                })
              }
            >
              Check again
            </button>
          )}
          {operation?.phase === "reset-unconfirmed" && (
            <button
              type="button"
              onClick={() => {
                if (controller.getState().operation !== operation) return;
                const recovery = operation.baseline?.recovery;
                controller.setState((s) => ({
                  operation: recovery
                    ? { ...recovery, phase: "recovered" }
                    : null,
                  ...(!s.pathEdit?.value.trim() && { pathEdit: undefined }),
                }));
                setError("");
              }}
            >
              Use saved path
            </button>
          )}
          {!saved && !operation && (
            <button type="button" onClick={() => void readSaved()}>
              Reload provider preferences
            </button>
          )}
          {operation?.phase === "recovered" &&
            (status?.state === "Running" || status?.state === "Stopped") && (
              <button type="button" onClick={() => void recoverService()}>
                {status?.state === "Running" ? "Restart Rio" : "Start Rio"}
              </button>
            )}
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
          {operation?.phase !== "unread" && operation?.phase !== "check" && (
            <p>Saved provider · {labels[saved.provider]}</p>
          )}
          {(operation?.phase === "recovered" || (error && !operation)) && (
            <p>
              {saved.provider === "openai"
                ? "Saved OpenAI auth path · " +
                  (saved.openai_auth_path ?? "Windows default")
                : "Saved Grok settings · " +
                  (xai.model ?? "grok-voice-3.0") +
                  " · " +
                  (xai.voice ?? "Sal") +
                  " · " +
                  xai.reasoning_effort}
            </p>
          )}
          <label>
            AI provider{" "}
            <select
              ref={selector}
              value={provider}
              disabled={busy}
              onChange={(e) =>
                setProviderEdit({
                  before: saved.provider,
                  value: e.target.value === "openai" ? "openai" : "grok",
                })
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
                    onChange={(e) => editField("model", e.target.value || null)}
                  />
                </label>
                <label>
                  Grok voice{" "}
                  <input
                    value={grok.voice ?? ""}
                    placeholder="Sal"
                    onChange={(e) => editField("voice", e.target.value || null)}
                  />
                </label>
                <label>
                  Grok reasoning effort{" "}
                  <select
                    value={grok.reasoning_effort}
                    onChange={(e) =>
                      editField("reasoning_effort", e.target.value)
                    }
                  >
                    <option value="high">High</option>
                    <option value="none">None</option>
                  </select>
                </label>
              </fieldset>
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
                  disabled={
                    busy ||
                    operation?.phase === "reset-unconfirmed" ||
                    operation?.phase === "unread"
                  }
                  onChange={(e) =>
                    setPathEdit({ before: savedPath, value: e.target.value })
                  }
                />
              </label>
              <p>
                Rio reads this file under the account running Rio. Clear the
                path to use %USERPROFILE%\.codex\auth.json.
              </p>
            </>
          )}
          {(providerConflict || pathConflict) && (
            <p role="alert">
              Saved provider preferences changed. Review the conflicting{" "}
              {providerConflict ? "provider" : "OpenAI path"} draft.
              <button
                type="button"
                onClick={() => {
                  if (providerConflict) setProviderEdit(undefined);
                  if (pathConflict) setPathEdit(undefined);
                }}
              >
                Use latest saved preferences
              </button>
            </p>
          )}
          {provider === "grok" && conflicts.length > 0 && (
            <p role="alert">
              Saved Grok settings changed for {conflicts.join(", ")}. Edit those
              fields again to confirm your values, or{" "}
              <button
                type="button"
                onClick={() =>
                  setEdits((previous) => {
                    const next = { ...previous };
                    for (const key of conflicts) delete next[key];
                    return next;
                  })
                }
              >
                Use latest saved values
              </button>
              .
            </p>
          )}
          {pending.length > 0 && (
            <p>
              {"Apply will commit: " + pending.join(", ") + "."}
              {uncertainPath &&
                " Running Rio restarts only if its effective configuration changes."}
            </p>
          )}
          <button
            type="button"
            disabled={
              (!!operation && operation.phase !== "recovered") ||
              reloadRequired ||
              providerConflict ||
              pathConflict ||
              !pending.length ||
              (provider === "grok" && conflicts.length > 0)
            }
            onClick={() => void apply()}
          >
            {running && (provider !== saved.provider || grokRestart)
              ? "Apply and restart Rio"
              : "Apply provider settings"}
          </button>
        </>
      )}
    </section>
  );
}

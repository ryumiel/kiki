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
  const {
    displayed: status,
    operation,
    unknownActivation,
    retired,
  } = useStore(useRioController());
  const voice = status?.rio_voice;
  const active =
    status?.state === "Running" && voice && voice.state !== "process_exited";
  return (
    <>
      <p role="status">
        {active
          ? labels[voice.provider] +
            " · " +
            ((operation && !operation.needsAttention) ||
            (unknownActivation &&
              unknownActivation.confirmedLaunch !== voice.launch) ||
            retired.has(voice.launch)
              ? "Readiness for the saved settings is unconfirmed"
              : readiness[voice.state])
          : voice?.state === "process_exited"
            ? readiness.process_exited
            : status?.state === "Stopped"
              ? "Rio stopped"
              : status?.state === "Running" && unknownActivation
                ? "Rio running · Readiness for the saved settings is unconfirmed"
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
  sessionId,
  xai,
  revision,
  reloadRequired,
  readRuntime,
  saveXai,
  credential,
}: {
  sessionId?: string | null;
  xai: XaiSettings;
  revision: string;
  reloadRequired: boolean;
  readRuntime: () => Promise<{ revision: string; xai: XaiSettings }>;
  saveXai: (next: XaiSettings) => Promise<string | null>;
  credential: React.ReactNode;
}) {
  const [saved, setSaved] = useState<RioPreferences | null>(null);
  const [providerEdit, setProviderEdit] = useState<{
    before: RioPreferences["provider"];
    value: RioPreferences["provider"];
  }>();
  const [pathEdit, setPathEdit] = useState<{ before: string; value: string }>();
  const provider = providerEdit?.value ?? saved?.provider ?? "grok";
  const savedPath = saved?.openai_auth_path ?? "";
  const auth = pathEdit?.value ?? savedPath;
  const providerConflict =
    !!providerEdit &&
    providerEdit.before !== saved?.provider &&
    provider !== saved?.provider;
  const pathConflict =
    provider === "openai" &&
    !!pathEdit &&
    pathEdit.before !== savedPath &&
    auth !== savedPath;
  useEffect(() => {
    if (!saved) return;
    setProviderEdit((e) => (e?.value === saved.provider ? undefined : e));
    setPathEdit((e) =>
      e?.value === (saved.openai_auth_path ?? "") ? undefined : e,
    );
  }, [saved]);
  const [edits, setEdits] = useState<
    Partial<
      Record<
        keyof XaiSettings,
        {
          before: string | null;
          value: string | null;
        }
      >
    >
  >({});
  useEffect(() => {
    setEdits((previous) => {
      let next = previous;
      for (const key of grokFields) {
        if (previous[key]?.value !== xai[key]) continue;
        if (next === previous) next = { ...previous };
        delete next[key];
      }
      return next;
    });
  }, [xai]);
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
  const controller = useRioController();
  const operation = useStore(controller, (s) => s.operation);
  const busy = Boolean(operation && !operation.needsAttention);
  const [reconciling, setReconciling] = useState(false);
  const [recoveryNote, setRecoveryNote] = useState("");
  const [canFinish, setCanFinish] = useState(false);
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
  useEffect(() => {
    if (available && visible) selector.current?.focus();
  }, [available, visible]);
  const status = useStore(controller, (s) => s.displayed);
  const running =
    status?.state === "Running" && status.rio_voice?.state !== "process_exited";
  const readSaved = useCallback(async () => {
    const prefs = await processApi.getRioPreferences().catch(() => null);
    if (!mounted.current) return;
    if (prefs) {
      setSaved(prefs);
      const interrupted = controller.getState().operation;
      if (interrupted) {
        setProviderEdit({
          before: interrupted.previousPreferences.provider,
          value: interrupted.preferences.provider,
        });
        if (interrupted.preferences.provider === "openai")
          setPathEdit({
            before: interrupted.previousPreferences.openai_auth_path ?? "",
            value: interrupted.preferences.openai_auth_path ?? "",
          });
        if (interrupted.grok) {
          const requested = interrupted.grok;
          setEdits(
            Object.fromEntries(
              grokFields
                .filter((k) => requested[k] !== interrupted.previousGrok[k])
                .map((k) => [
                  k,
                  { before: interrupted.previousGrok[k], value: requested[k] },
                ]),
            ),
          );
        }
      }
    } else setError("Provider preferences unavailable.");
  }, [controller]);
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
    provider === "grok" && grokFields.some((k) => xai[k] !== grok[k]);
  if (grokChanged) {
    if (grok.model !== xai.model)
      pending.push("Grok model: " + (grok.model ?? "grok-voice-3.0"));
    if (grok.voice !== xai.voice)
      pending.push("Grok voice: " + (grok.voice ?? "Sal"));
    if (grok.reasoning_effort !== xai.reasoning_effort)
      pending.push("Grok reasoning effort: " + grok.reasoning_effort);
  }
  const observeProcess = controller.getState().refresh;
  // A restart-relevant acknowledgment covers the child owned under the supervisor lock.
  async function observeConfirmedReplacement(
    provider: RioPreferences["provider"],
  ) {
    controller.setState({
      unknownActivation: { acknowledgedProvider: provider },
    });
    await observeProcess();
  }
  async function reconcile(finish = false) {
    if (reconciling || busy) return;
    const interrupted = controller.getState().operation;
    setReconciling(true);
    try {
      const [runtime, prefs, processes] = await Promise.all([
        readRuntime().catch(() => null),
        processApi.getRioPreferences().catch(() => null),
        observeProcess(),
      ]);
      if (!mounted.current || controller.getState().operation !== interrupted)
        return;
      if (!runtime || !prefs || !processes) {
        setError(
          "Saved settings or observed Rio status unavailable. Reload before retrying.",
        );
        return;
      }
      setSaved(prefs);
      setCanFinish(false);
      if (interrupted) {
        const rio = processes.find((p) => p.name === "Rio");
        const evidence = controller.getState().unknownActivation;
        if (evidence?.needsOwnerRead && interrupted.grok) {
          // Both owners were reread. Even if the attempted save never persisted,
          // the observed launch may predate that read. Keep it as the baseline
          // until Stop or a different confirmed launch establishes activation.
          controller.setState({
            unknownActivation:
              rio?.state === "Stopped"
                ? null
                : { firstLaunch: rio?.rio_voice?.launch },
            verifyTransitions: true,
          });
        }
        if (
          controller
            .getState()
            .confirmRejection(interrupted, prefs, runtime, rio) === "wait"
        ) {
          setRecoveryNote(
            "Saved settings are unchanged. Reload when Rio reports readiness for its original launch.",
          );
          return;
        }
        const sameLaunch =
          rio?.state === "Stopped" ||
          (rio?.state === "Running" &&
            Boolean(interrupted.launch) &&
            rio.rio_voice?.launch === interrupted.launch);
        const ownerUnchanged =
          interrupted.savedRevision === runtime.revision &&
          interrupted.grok &&
          grokFields.every((k) => interrupted.grok?.[k] === runtime.xai[k]);
        const prefsUnchanged =
          prefs.provider === interrupted.previousPreferences.provider &&
          prefs.openai_auth_path ===
            interrupted.previousPreferences.openai_auth_path;
        if (
          interrupted.rioStep === "pending" &&
          ownerUnchanged &&
          prefsUnchanged &&
          sameLaunch
        ) {
          if (!finish) {
            setCanFinish(true);
            setRecoveryNote(
              "Grok settings were saved. Provider Apply is still pending.",
            );
            return;
          }
          controller.setState({
            operation: {
              ...interrupted,
              rioStep: "submitted",
              needsAttention: false,
            },
          });
          try {
            const applied = await processApi.applyRioPreferences(
              interrupted.preferences,
              true,
            );
            await observeConfirmedReplacement(applied.provider);
            if (!mounted.current) {
              controller.setState({
                operation: {
                  ...interrupted,
                  rioStep: "confirmed",
                  needsAttention: true,
                },
              });
              return;
            }
            setSaved(applied);
            setRecoveryNote("");
          } catch {
            controller.setState({
              operation: {
                ...interrupted,
                rioStep: "submitted",
                needsAttention: true,
              },
            });
            if (mounted.current)
              setError(
                "Provider Apply outcome is unconfirmed. Reload before retrying.",
              );
            return;
          } finally {
            await observeProcess();
          }
        } else if (
          interrupted.rioStep !== "pending" ||
          (interrupted.grok &&
            runtime.revision !== interrupted.expectedRevision)
        ) {
          setRecoveryNote(
            interrupted.rioStep === "confirmed"
              ? "Saved settings and Rio status reloaded. Provider Apply completed."
              : "Saved settings and Rio status reloaded. The interrupted operation’s outcome is unconfirmed. Review the observed launch before using Rio service controls.",
          );
        } else {
          setRecoveryNote("");
        }
      }
      setError("");
      controller.setState({ operation: null });
    } finally {
      if (mounted.current) setReconciling(false);
    }
  }
  async function apply() {
    if (
      !saved ||
      reloadRequired ||
      busy ||
      providerConflict ||
      pathConflict ||
      !pending.length ||
      (provider === "grok" && conflicts.length)
    )
      return;
    if (controller.getState().operation) return;
    const couldHaveLoadedSettings =
      !status || running || status.state === "Starting";
    const retiring = couldHaveLoadedSettings
      ? status?.rio_voice?.launch
      : undefined;
    const newlyRetired =
      retiring && !controller.getState().retired.has(retiring)
        ? retiring
        : undefined;
    const missingLaunch = couldHaveLoadedSettings && !retiring;
    const previousUnknownActivation = controller.getState().unknownActivation;
    let admitted: ProviderApplyRecord = {
      sessionId: sessionId ?? null,
      expectedRevision: revision,
      preferences: { provider, openai_auth_path: path },
      grok: grokChanged ? grok : null,
      previousGrok: xai,
      launch: retiring,
      retiredForApply: Boolean(newlyRetired),
      rejectedUnchanged: false,
      savedRevision: null,
      previousPreferences: saved,
      rioStep: "pending",
      needsAttention: false,
    };
    controller.getState().invalidateRead();
    controller.setState({
      operation: admitted,
      ...(missingLaunch && { unknownActivation: {} }),
    });
    setError("");
    setRecoveryNote("");
    try {
      if (newlyRetired) controller.getState().retire(newlyRetired);
      const savedRevision = grokChanged ? await saveXai(grok) : null;
      admitted = { ...admitted, savedRevision };
      const hint = admitted.savedRevision !== null;
      if (!mounted.current) throw new Error("Settings presentation retired");
      admitted = { ...admitted, rioStep: "submitted" };
      controller.setState({ operation: admitted });
      const current = await processApi.applyRioPreferences(
        { provider, openai_auth_path: path },
        hint,
      );
      if (
        hint ||
        current.provider !== saved.provider ||
        (current.provider === "openai" &&
          current.openai_auth_path !== saved.openai_auth_path)
      ) {
        await observeConfirmedReplacement(current.provider);
      }
      if (
        !hint &&
        current.provider === saved.provider &&
        current.openai_auth_path === saved.openai_auth_path
      ) {
        if (newlyRetired) controller.getState().restore(newlyRetired);
        if (missingLaunch)
          controller.setState({ unknownActivation: previousUnknownActivation });
      }
      if (!mounted.current) {
        controller.setState({
          operation: {
            ...admitted,
            rioStep: "confirmed",
            needsAttention: true,
          },
        });
        return;
      }
      controller.setState({ operation: null });
      if (grokChanged) setEdits({});
      setSaved(current);
      setProviderEdit(undefined);
      if (provider === "openai") setPathEdit(undefined);
    } catch (cause) {
      admitted = {
        ...admitted,
        rejectedUnchanged: cause instanceof ProviderSaveUnchanged,
        needsAttention: true,
      };
      controller.setState({
        operation: admitted,
        ...(grokChanged &&
          !admitted.rejectedUnchanged && {
            unknownActivation: { needsOwnerRead: true },
          }),
      });
      if (!mounted.current) return;
      setError(
        "Apply did not complete. Check the saved settings and observed Rio status before retrying.",
      );
      const current = await processApi.getRioPreferences().catch(() => null);
      if (current && mounted.current) {
        setSaved(current);

        if (admitted.rejectedUnchanged) {
          const [runtime, processes] = await Promise.all([
            readRuntime().catch(() => null),
            observeProcess(),
          ]);
          if (runtime && processes)
            controller.getState().confirmRejection(
              admitted,
              current,
              runtime,
              processes.find((p) => p.name === "Rio"),
            );
        } else if (
          !grokChanged &&
          newlyRetired &&
          current.provider === saved.provider &&
          current.openai_auth_path === saved.openai_auth_path
        )
          controller.getState().restore(newlyRetired);
      }
    } finally {
      await observeProcess();
    }
  }
  return (
    <section className="panel">
      <RioProviderStatus />
      {busy && <p role="status">Applying provider settings…</p>}
      {recoveryNote && <p role="status">{recoveryNote}</p>}
      {operation?.savedRevision &&
        operation.rioStep === "pending" &&
        canFinish && (
          <button
            type="button"
            disabled={busy || reconciling}
            onClick={() => void reconcile(true)}
          >
            Finish provider Apply
          </button>
        )}
      {(error || operation?.needsAttention) && (
        <div role="alert">
          {error ||
            (operation?.rioStep === "confirmed"
              ? "Provider Apply completed. Reload to see the saved settings and observed Rio status."
              : "Provider settings need attention. Check the saved settings and observed Rio status.")}{" "}
          <button
            type="button"
            disabled={busy || reconciling || reloadRequired}
            onClick={() => void reconcile()}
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
              {provider === "openai" && !path && saved.provider === "openai"
                ? "Restore the Windows default. Running Rio restarts only if the effective path changes."
                : "Apply will commit: " + pending.join(", ") + "."}
            </p>
          )}
          <button
            type="button"
            disabled={
              Boolean(operation) ||
              reloadRequired ||
              providerConflict ||
              pathConflict ||
              !pending.length ||
              (provider === "grok" && conflicts.length > 0)
            }
            onClick={() => void apply()}
          >
            {running &&
            !(provider === "openai" && !path && saved.provider === "openai")
              ? "Apply and restart Rio"
              : "Apply provider settings"}
          </button>
        </>
      )}
    </section>
  );
}

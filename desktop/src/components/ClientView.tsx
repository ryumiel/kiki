import {
  IonApp,
  IonBadge,
  IonButton,
  IonButtons,
  IonContent,
  IonFooter,
  IonHeader,
  IonItem,
  IonList,
  IonModal,
  IonPage,
  IonSelect,
  IonSelectOption,
  IonTitle,
  IonToolbar,
  setupIonicReact,
} from "@ionic/react";
import "@ionic/react/css/core.css";
import "./ClientView.css";
import {
  useCallback,
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import type { NativeStateEnvelope } from "../contracts/NativeStateEnvelope";
import {
  type BootstrapSnapshot,
  beginOwnedEffect,
  type ClientSnapshot,
  cleanupOwnedEffect,
  endClient,
  reserveOwnedEffect,
  selectClientDevice,
  selectLocalIntegrationTarget,
} from "../core/deploymentApi";
import {
  nativeClientProjection,
  nativeStateObservation,
} from "../core/nativeStateObservation";
import { useSettingsSession } from "../core/useSettingsSession";
import { AudioStatusPanel } from "./AudioStatusPanel";
import { ClientTranscript } from "./ClientTranscript";
import { DeploymentSettings } from "./DeploymentSettings";
import { FrontendSettingsHost } from "./settings/SettingsModule";

setupIonicReact();

type VoiceIntent = {
  reservation: Promise<string>;
  gesture?: string;
  feedbackId: number;
  source: string | null;
  beginSubmitted: boolean;
  cancelRefresh?: () => void;
  operationGeneration?: number;
};

function attachmentIdentity(envelope: NativeStateEnvelope | null) {
  if (!envelope) return null;
  const { target_id, worker_instance_id, rio_attachment_id, connection_id } =
    envelope.identity;
  // A subscription changes on resume. The native source epoch is the suffix
  // carried across subscriptions within that same attachment lifetime.
  return JSON.stringify([
    target_id,
    worker_instance_id,
    rio_attachment_id,
    connection_id.split(":")[1],
  ]);
}

function sourceIsCurrent(source: string | null) {
  return (
    source === attachmentIdentity(nativeClientProjection.getState().envelope)
  );
}

export function ClientView({
  bootstrap,
  onBootstrap,
  eligible,
  surfaceVisible,
  desktopFrontend,
  connection,
  onConnect,
  retryObservation,
  clearConnectError,
}: {
  bootstrap: BootstrapSnapshot;
  onBootstrap: (next: BootstrapSnapshot) => void;
  eligible: boolean;
  surfaceVisible: boolean;
  desktopFrontend: boolean;
  connection: { pending: boolean; error: string | null };
  onConnect: (
    endpoint: string,
    release: () => Promise<unknown>,
  ) => Promise<void>;
  retryObservation: () => void;
  clearConnectError: () => void;
}) {
  const { envelope, paused, unavailable } = useSyncExternalStore(
    nativeClientProjection.subscribe,
    nativeClientProjection.getState,
  );
  const client = paused ? null : (envelope?.snapshot ?? null);
  const transcriptSource = attachmentIdentity(envelope);
  const [endpoint, setEndpoint] = useState<string | null>(null);
  const connecting = connection.pending;
  const [settings, setSettings] = useState<number | null>(null);
  const [dismissing, setDismissing] = useState<number | null>(null);
  const settingsOpening = useRef<number | null>(null);
  const modalGeneration = useRef(0);
  const [selection, setSelection] = useState<string | null>(null);
  const selectionInFlight = useRef<number | null>(null);
  const openingSuspended = useCallback(
    () =>
      settings === null ||
      settingsOpening.current !== settings ||
      selectionInFlight.current === settings,
    [settings],
  );
  const { view, retire, resume } = useSettingsSession(
    settings !== null && dismissing !== settings && surfaceVisible,
    true,
    desktopFrontend,
    openingSuspended,
  );

  function openSettings() {
    if (
      !surfaceVisible ||
      document.hidden ||
      settingsOpening.current !== null ||
      settings !== null
    )
      return;
    const next = ++modalGeneration.current;
    settingsOpening.current = next;
    setSettings(next);
  }

  const closeSettings = useCallback(
    (presentation: number | null) => {
      if (presentation === null || settingsOpening.current !== presentation)
        return;
      settingsOpening.current = null;
      retire();
      setDismissing(presentation);
    },
    [retire],
  );

  useEffect(() => {
    if (settings === null) return;
    if (!surfaceVisible) closeSettings(settings);
    if (desktopFrontend) return;
    const onVisibilityChange = () => {
      if (document.hidden) closeSettings(settings);
    };
    const onPageHide = () => closeSettings(settings);
    onVisibilityChange();
    document.addEventListener("visibilitychange", onVisibilityChange);
    window.addEventListener("pagehide", onPageHide);
    return () => {
      document.removeEventListener("visibilitychange", onVisibilityChange);
      window.removeEventListener("pagehide", onPageHide);
    };
  }, [closeSettings, desktopFrontend, settings, surfaceVisible]);

  async function selectLocalIntegration(
    presentation: number | null,
    grant: string | null,
  ) {
    if (presentation === null || !grant || selectionInFlight.current !== null)
      return;
    selectionInFlight.current = presentation;
    setSelection("Selecting local Integration…");
    try {
      const result = await selectLocalIntegrationTarget(grant);
      if (settingsOpening.current !== presentation) return;
      setSelection(
        result.selected
          ? "Local Integration selected."
          : "Local Integration unavailable.",
      );
      if (result.changed) closeSettings(presentation);
    } catch (error) {
      if (settingsOpening.current === presentation) {
        setSelection(String(error));
        closeSettings(presentation);
      }
    } finally {
      selectionInFlight.current = null;
      if (settingsOpening.current !== null) resume();
    }
  }
  const [pressing, setPressing] = useState(false);
  const [commandError, setError] = useState<
    string | { message: string; source: string } | null
  >(null);
  const error =
    typeof commandError === "string"
      ? commandError
      : commandError && commandError.source === transcriptSource
        ? commandError.message
        : null;
  const commandId = useRef(0);
  const mounted = useRef(true);
  const startIntent = useRef<VoiceIntent | null>(null);
  const pressIntent = useRef<VoiceIntent | null>(null);
  const [starting, setStarting] = useState(false);
  const cancelIntent = useCallback(
    (kind: "start" | "press", gesture?: string) => {
      const slot = kind === "start" ? startIntent : pressIntent;
      const intent = slot.current;
      if (!intent || (gesture !== undefined && gesture !== intent.gesture))
        return Promise.resolve();
      slot.current = null;
      intent.cancelRefresh?.();
      if (mounted.current) {
        if (kind === "press") setPressing(false);
        else setStarting(false);
      }
      return intent.reservation
        .then(cleanupOwnedEffect, () => {})
        .catch((cause) => {
          if (
            mounted.current &&
            commandId.current === intent.feedbackId &&
            sourceIsCurrent(intent.source)
          ) {
            setError(String(cause));
          }
        });
    },
    [],
  );
  function beginIntent(kind: "start" | "press", gesture?: string) {
    const slot = kind === "start" ? startIntent : pressIntent;
    if (!eligible || connecting || slot.current) return;
    const current = ++commandId.current;
    const source = transcriptSource;
    const intent: VoiceIntent = {
      gesture,
      feedbackId: current,
      source,
      beginSubmitted: false,
      reservation: reserveOwnedEffect(kind).then(({ token }) => token),
    };
    slot.current = intent;
    clearConnectError();
    setError(null);
    if (kind === "press") setPressing(true);
    else setStarting(true);
    void intent.reservation
      .then(async (token) => {
        if (slot.current !== intent) return;
        if (!sourceIsCurrent(source)) {
          void cancelIntent(kind);
          return;
        }
        intent.beginSubmitted = true;
        await beginOwnedEffect(token);
      })
      .then(() => {
        if (kind === "start" && slot.current === intent) {
          // A read already in flight may describe the state before admission.
          intent.cancelRefresh = nativeStateObservation.refresh((snapshot) => {
            if (startIntent.current !== intent || !sourceIsCurrent(source))
              return;
            if (snapshot.operation_active) {
              intent.operationGeneration = snapshot.operation_generation;
              setStarting(false);
            } else {
              void cancelIntent("start");
            }
          });
        }
      })
      .catch((cause) => {
        if (slot.current !== intent) return;
        void cancelIntent(kind);
        if (
          mounted.current &&
          commandId.current === current &&
          sourceIsCurrent(source)
        ) {
          setError(String(cause));
        }
      });
  }
  useEffect(() => {
    mounted.current = true;
    const release = () => {
      void cancelIntent("press");
    };
    const visibility = () => {
      if (document.hidden) release();
    };
    window.addEventListener("blur", release);
    document.addEventListener("visibilitychange", visibility);
    return () => {
      mounted.current = false;
      commandId.current++;
      window.removeEventListener("blur", release);
      document.removeEventListener("visibilitychange", visibility);
      release();
      void cancelIntent("start");
    };
  }, [cancelIntent]);
  const lastSource = useRef(transcriptSource);
  useEffect(() => {
    // Missing observations do not establish that the native operation retired.
    if (transcriptSource === null || lastSource.current === transcriptSource)
      return;
    lastSource.current = transcriptSource;
    commandId.current++;
    setError(null);
    void cancelIntent("press");
    void cancelIntent("start");
  }, [transcriptSource, cancelIntent]);
  async function run(
    action: () => Promise<ClientSnapshot>,
    { retainAcrossObservationClear = false } = {},
  ) {
    const current = ++commandId.current;
    const source = retainAcrossObservationClear
      ? (transcriptSource ?? lastSource.current)
      : transcriptSource;
    try {
      clearConnectError();
      setError(null);
      await action();
    } catch (e) {
      if (!mounted.current || current !== commandId.current) return;
      if (retainAcrossObservationClear && source !== null) {
        const observed = attachmentIdentity(
          nativeClientProjection.getState().envelope,
        );
        if (observed === null || observed === source) {
          setError({ message: String(e), source });
        }
      } else if (sourceIsCurrent(source)) {
        setError(String(e));
      }
    }
  }
  useEffect(() => {
    if (
      startIntent.current?.operationGeneration !== undefined &&
      client &&
      (!client.operation_active ||
        startIntent.current.operationGeneration !== client.operation_generation)
    ) {
      void cancelIntent("start");
    }
  }, [client, cancelIntent]);
  const mode =
    client?.service_ready &&
    client.authorized &&
    (((client.conversation_mode === "general" ||
      client.conversation_mode === "training") &&
      client.core_applicable === false) ||
      (client.conversation_mode === "dcs" && client.core_applicable === true))
      ? client.conversation_mode
      : null;
  const restartRequired =
    bootstrap.restart_required || client?.restart_required;
  const canStart =
    eligible &&
    !!client &&
    !!mode &&
    !connecting &&
    !restartRequired &&
    client.service_ready &&
    client.authorized &&
    client.input_ready &&
    client.output_ready;
  const canTalk =
    canStart && !!client?.operation_active && client.provider_ready;
  const transmitting = canTalk && !!client?.ptt_pressed;
  const requesting = canTalk && pressing && !transmitting;
  useEffect(() => {
    if (!canTalk) void cancelIntent("press");
  }, [canTalk, cancelIntent]);
  const status = restartRequired
    ? "Restart required"
    : !client?.service_ready
      ? "Disconnected"
      : !client.authorized
        ? "Authorization unavailable"
        : !client.input_ready || !client.output_ready
          ? "Check devices"
          : transmitting
            ? "Transmitting"
            : client.operation_active
              ? client.provider_ready
                ? "Session active"
                : "Provider unavailable"
              : "Ready to start";
  const modeLabel =
    mode === "training"
      ? "Training"
      : mode === "general"
        ? "General"
        : mode === "dcs"
          ? "DCS"
          : "Unknown";
  const recovery = (
    <div className="client-recovery" role="status">
      {unavailable ??
        (paused ? "Native state observation paused." : client?.recovery) ??
        "Checking client state…"}
      {unavailable &&
        eligible &&
        !connecting &&
        nativeStateObservation.canRetry() && (
          <IonButton onClick={retryObservation}>Retry</IonButton>
        )}
      {restartRequired && (
        <span> Restart Kiki to apply the saved deployment mode.</span>
      )}
    </div>
  );
  const end = () => {
    void cancelIntent("press");
    // Once Begin is submitted, the legacy End owns this click's acknowledgement.
    // Cancel an earlier reservation so a late token cannot dispatch Begin.
    if (!startIntent.current?.beginSubmitted) void cancelIntent("start");
    void run(endClient, { retainAcrossObservationClear: true });
  };
  return (
    <IonApp className="client-shell">
      <IonPage>
        <IonHeader>
          <IonToolbar>
            <IonTitle>
              <h1 className="client-title">Rio client</h1>
            </IonTitle>
            <IonButtons slot="end">
              <IonButton
                onClick={() => {
                  void cancelIntent("press");
                  void openSettings();
                }}
              >
                Settings
              </IonButton>
            </IonButtons>
          </IonToolbar>
          <div className="client-status">
            <IonBadge aria-label={`Conversation mode: ${modeLabel}`}>
              {modeLabel}
            </IonBadge>
            <span>{status}</span>
          </div>
          <form
            className="client-connect"
            onSubmit={(event) => {
              event.preventDefault();
              if (!eligible || connecting || restartRequired) return;
              commandId.current++;
              setError(null);
              void onConnect(endpoint ?? client?.endpoint ?? "", async () => {
                await Promise.all([
                  cancelIntent("press"),
                  cancelIntent("start"),
                ]);
              });
            }}
          >
            <label htmlFor="rio-endpoint">Rio Host</label>
            <input
              id="rio-endpoint"
              type="text"
              inputMode="url"
              autoCapitalize="none"
              autoCorrect="off"
              spellCheck={false}
              maxLength={256}
              placeholder="tcp://192.168.1.20:7202"
              value={endpoint ?? client?.endpoint ?? ""}
              onChange={(event) => setEndpoint(event.target.value)}
            />
            <IonButton
              type="submit"
              disabled={!eligible || connecting || !!restartRequired}
            >
              {connecting ? "Connecting…" : "Connect / Recover"}
            </IonButton>
          </form>
          {recovery}
          {eligible && <AudioStatusPanel />}
          {(error ?? connection.error) && (
            <p className="client-error" role="alert">
              {error ?? connection.error}
            </p>
          )}
        </IonHeader>
        <ClientTranscript
          key={transcriptSource ?? "unobserved"}
          entries={envelope?.snapshot.transcript}
        />
        <IonFooter>
          <div className="client-controls">
            <div className="client-session-controls">
              <IonButton
                fill="outline"
                disabled={!canStart || starting || !!client?.operation_active}
                onClick={() => beginIntent("start")}
              >
                {starting ? "Starting…" : "Start"}
              </IonButton>
              <IonButton fill="outline" disabled={connecting} onClick={end}>
                End
              </IonButton>
              <IonButton
                className={`client-ptt ${transmitting ? "client-transmitting" : ""}`}
                aria-label="PTT"
                // Ionic forwards dynamic ARIA attributes from string props.
                aria-pressed={transmitting ? "true" : "false"}
                disabled={!canTalk}
                onPointerDown={(e) => {
                  if (canTalk) beginIntent("press", `pointer:${e.pointerId}`);
                }}
                onPointerUp={(e) =>
                  void cancelIntent("press", `pointer:${e.pointerId}`)
                }
                onPointerCancel={(e) =>
                  void cancelIntent("press", `pointer:${e.pointerId}`)
                }
                onPointerLeave={(e) =>
                  void cancelIntent("press", `pointer:${e.pointerId}`)
                }
                onBlur={() => void cancelIntent("press")}
                onKeyDown={(e) => {
                  if (e.key === " " || e.key === "Enter") {
                    e.preventDefault();
                    if (canTalk && !e.repeat)
                      beginIntent("press", `key:${e.key}`);
                  }
                }}
                onKeyUp={(e) => {
                  if (e.key === " " || e.key === "Enter") {
                    e.preventDefault();
                    void cancelIntent("press", `key:${e.key}`);
                  }
                }}
              >
                {transmitting
                  ? "Transmitting…"
                  : requesting
                    ? "Requesting…"
                    : "Hold to talk"}
              </IonButton>
            </div>
            <div className="client-control-hint">
              {transmitting
                ? "Release to stop transmitting"
                : canTalk
                  ? "Hold the button while speaking"
                  : "Start a session to use push-to-talk"}
            </div>
          </div>
        </IonFooter>
        <IonModal
          className="client-shell client-settings"
          aria-label="Conversation settings"
          key={settings ?? "settings-closed"}
          isOpen={settings !== null && dismissing !== settings}
          onWillDismiss={() => closeSettings(settings)}
          onDidDismiss={() => {
            setSettings((current) => (current === settings ? null : current));
            setDismissing((current) => (current === settings ? null : current));
          }}
        >
          <IonHeader>
            <IonToolbar>
              <IonTitle>Conversation settings</IonTitle>
              <IonButtons slot="end">
                <IonButton onClick={() => closeSettings(settings)}>
                  Done
                </IonButton>
              </IonButtons>
            </IonToolbar>
          </IonHeader>
          <IonContent>
            <div className="client-settings-body">
              <h2>This client</h2>
              <IonList>
                {(["input", "output"] as const).map((kind) => (
                  <IonItem key={kind}>
                    <IonSelect
                      label={`${kind === "input" ? "Input" : "Output"} device`}
                      interface="popover"
                      disabled={
                        !client ||
                        !client[
                          kind === "input"
                            ? "available_inputs"
                            : "available_outputs"
                        ].length ||
                        client.operation_active ||
                        !!restartRequired
                      }
                      value={
                        client?.[
                          kind === "input"
                            ? "selected_input"
                            : "selected_output"
                        ] ?? ""
                      }
                      onIonChange={(e) =>
                        void run(() => selectClientDevice(kind, e.detail.value))
                      }
                    >
                      <IonSelectOption value="" disabled>
                        Unavailable
                      </IonSelectOption>
                      {client?.[
                        kind === "input"
                          ? "available_inputs"
                          : "available_outputs"
                      ].map((name) => (
                        <IonSelectOption key={name} value={name}>
                          {client.device_names?.[name] || name}
                        </IonSelectOption>
                      ))}
                    </IonSelect>
                  </IonItem>
                ))}
              </IonList>
              {restartRequired ? (
                <p>Restart Kiki to change audio devices.</p>
              ) : client?.operation_active ? (
                <p>
                  End the session on the conversation screen to change audio
                  devices.
                </p>
              ) : null}
              <p>Endpoint: {client?.endpoint ?? "Loading…"}</p>
              <p>
                Rio service: {client?.service_ready ? "ready" : "unavailable"}
                {"; "}
                authorization:{" "}
                {client?.authorized ? "authorized" : "unavailable"}
              </p>
              <p>
                Provider:{" "}
                {client?.provider_ready
                  ? "ready"
                  : client?.operation_active
                    ? "unavailable"
                    : "not started"}
              </p>
              <p>
                Core actions:{" "}
                {mode === "general" || mode === "training"
                  ? "not applicable"
                  : mode === "dcs"
                    ? client?.core_ready
                      ? "ready"
                      : "unavailable"
                    : "unknown"}
              </p>
              {mode === "training" ? (
                <p>
                  Fallon departure training. Start, then hold PTT and say “Begin
                  the drill”. Request help or review at any time; End discards
                  the drill. No Core or DCS actions.
                </p>
              ) : mode === "general" ? (
                <p>
                  General conversation has no action tools and does not require
                  Core or DCS.
                </p>
              ) : mode === "dcs" ? (
                <section>
                  <h2>Observed actions</h2>
                  <pre>
                    {client?.observed_actions.length
                      ? client.observed_actions.join("\n")
                      : "No observed actions; Core readiness is independent of voice readiness."}
                  </pre>
                </section>
              ) : null}
              {desktopFrontend && (
                <section aria-label="Integration">
                  <h2>Selected Integration</h2>
                  <IonButton
                    disabled={!view?.presentation}
                    onClick={() =>
                      void selectLocalIntegration(
                        settings,
                        view?.presentation ?? null,
                      )
                    }
                  >
                    Select local Integration
                  </IonButton>
                  {selection && <p role="status">{selection}</p>}
                  {view?.error && <p role="status">{view.error}</p>}
                  {view?.adapter && (
                    <FrontendSettingsHost adapter={view.adapter} />
                  )}
                </section>
              )}
              {!desktopFrontend &&
                bootstrap.config_path !== "ios-client-only" && (
                  <DeploymentSettings
                    bootstrap={bootstrap}
                    onChange={onBootstrap}
                  />
                )}
              <p>
                Core and Rio runtime controls, patching, local capture, VR and
                intent testing are unavailable in Rio client mode.
              </p>
            </div>
          </IonContent>
          <IonFooter>
            {recovery}

            {(error ?? connection.error) && (
              <p className="client-error" role="alert">
                {error ?? connection.error}
              </p>
            )}
          </IonFooter>
        </IonModal>
      </IonPage>
    </IonApp>
  );
}

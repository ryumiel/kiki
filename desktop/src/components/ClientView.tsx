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
import {
  type BootstrapSnapshot,
  beginOwnedEffect,
  type ClientSnapshot,
  cleanupOwnedEffect,
  connectClient,
  endClient,
  reserveOwnedEffect,
  selectClientDevice,
} from "../core/deploymentApi";
import { nativeStateObservation } from "../core/nativeStateObservation";
import { nativeClientStore } from "../stores/nativeClientStore";
import { AudioStatusPanel } from "./AudioStatusPanel";
import { ClientTranscript } from "./ClientTranscript";
import { DeploymentSettings } from "./DeploymentSettings";

setupIonicReact();

type VoiceIntent = {
  reservation: Promise<string>;
  feedbackId: number;
  beginSubmitted: boolean;
  cancelRefresh?: () => void;
  observedAdmission?: boolean;
};

export function ClientView({
  bootstrap,
  onBootstrap,
}: {
  bootstrap: BootstrapSnapshot;
  onBootstrap: (next: BootstrapSnapshot) => void;
}) {
  const { envelope, paused, unavailable } = useSyncExternalStore(
    nativeClientStore.subscribe,
    nativeClientStore.getState,
  );
  const client = paused ? null : (envelope?.snapshot ?? null);
  const transcriptSource =
    envelope &&
    JSON.stringify([
      envelope.identity.target_id,
      envelope.identity.worker_instance_id,
      envelope.identity.rio_attachment_id,
    ]);
  const [endpoint, setEndpoint] = useState<string | null>(null);
  const [connecting, setConnecting] = useState(false);
  const [settings, setSettings] = useState(false);
  const [pressing, setPressing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const commandId = useRef(0);
  const mounted = useRef(true);
  const startIntent = useRef<VoiceIntent | null>(null);
  const pressIntent = useRef<VoiceIntent | null>(null);
  const [starting, setStarting] = useState(false);
  const cancelIntent = useCallback((kind: "start" | "press") => {
    const slot = kind === "start" ? startIntent : pressIntent;
    const intent = slot.current;
    if (!intent) return;
    slot.current = null;
    intent.cancelRefresh?.();
    if (mounted.current) {
      if (kind === "press") setPressing(false);
      else setStarting(false);
    }
    void intent.reservation
      .then(cleanupOwnedEffect, () => {})
      .catch((cause) => {
        if (mounted.current && commandId.current === intent.feedbackId) {
          setError(String(cause));
        }
      });
  }, []);
  function beginIntent(kind: "start" | "press") {
    const slot = kind === "start" ? startIntent : pressIntent;
    if (slot.current) return;
    const current = ++commandId.current;
    const intent: VoiceIntent = {
      feedbackId: current,
      beginSubmitted: false,
      reservation: reserveOwnedEffect(kind).then(({ token }) => token),
    };
    slot.current = intent;
    setError(null);
    if (kind === "press") setPressing(true);
    else setStarting(true);
    void intent.reservation
      .then(async (token) => {
        if (slot.current !== intent) return;
        intent.beginSubmitted = true;
        await beginOwnedEffect(token);
      })
      .then(() => {
        if (kind === "start" && slot.current === intent) {
          // A read already in flight may describe the state before admission.
          intent.cancelRefresh = nativeStateObservation.refresh((snapshot) => {
            if (startIntent.current !== intent) return;
            if (snapshot.operation_active) {
              intent.observedAdmission = true;
              setStarting(false);
            } else {
              cancelIntent("start");
            }
          });
        }
      })
      .catch((cause) => {
        if (slot.current !== intent) return;
        cancelIntent(kind);
        if (mounted.current && commandId.current === current) {
          setError(String(cause));
        }
      });
  }
  useEffect(() => {
    mounted.current = true;
    nativeStateObservation.setEligible(!document.hidden && document.hasFocus());
    const release = () => cancelIntent("press");
    const blur = () => {
      release();
      nativeStateObservation.setEligible(false);
    };
    const focus = () => {
      nativeStateObservation.setEligible(!document.hidden);
      nativeStateObservation.retry();
    };
    const visibility = () => {
      if (document.hidden) blur();
      else focus();
    };
    window.addEventListener("blur", blur);
    window.addEventListener("focus", focus);
    document.addEventListener("visibilitychange", visibility);
    return () => {
      mounted.current = false;
      commandId.current++;
      nativeStateObservation.setEligible(false);
      window.removeEventListener("blur", blur);
      window.removeEventListener("focus", focus);
      document.removeEventListener("visibilitychange", visibility);
      release();
      cancelIntent("start");
    };
  }, [cancelIntent]);
  async function run(action: () => Promise<ClientSnapshot>) {
    const current = ++commandId.current;
    try {
      setError(null);
      await action();
    } catch (e) {
      if (mounted.current && current === commandId.current) {
        setError(String(e));
      }
    }
  }
  function ptt(pressed: boolean) {
    if (pressed) beginIntent("press");
    else cancelIntent("press");
  }
  useEffect(() => {
    if (
      startIntent.current?.observedAdmission &&
      client &&
      !client.operation_active
    ) {
      cancelIntent("start");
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
    if (!canTalk) cancelIntent("press");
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
      {unavailable && (
        <IonButton onClick={() => nativeStateObservation.retry()}>
          Retry
        </IonButton>
      )}
      {restartRequired && (
        <span> Restart Kiki to apply the saved deployment mode.</span>
      )}
    </div>
  );
  const end = () => {
    ptt(false);
    // Once Begin is submitted, the legacy End owns this click's acknowledgement.
    // Cancel an earlier reservation so a late token cannot dispatch Begin.
    if (!startIntent.current?.beginSubmitted) cancelIntent("start");
    void run(endClient);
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
                  ptt(false);
                  setSettings(true);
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
              const connectSettled = nativeStateObservation.beginConnect();
              if (!connectSettled) return;
              // Settle the old utterance before Connect can fail while retaining
              // that attachment. Do not erase the only release bookkeeping.
              ptt(false);
              cancelIntent("start");
              setConnecting(true);
              void run(() =>
                connectClient(endpoint ?? client?.endpoint ?? ""),
              ).finally(() => {
                connectSettled();
                if (mounted.current) setConnecting(false);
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
            <IonButton type="submit" disabled={connecting || !!restartRequired}>
              {connecting ? "Connecting…" : "Connect / Recover"}
            </IonButton>
          </form>
          {recovery}
          <AudioStatusPanel />
          {error && (
            <p className="client-error" role="alert">
              {error}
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
                Start
              </IonButton>
              <IonButton fill="outline" disabled={connecting} onClick={end}>
                End
              </IonButton>
              <IonButton
                className={`client-ptt ${transmitting ? "client-transmitting" : ""}`}
                aria-label="PTT"
                aria-pressed={transmitting}
                disabled={!canTalk}
                onPointerDown={() => ptt(true)}
                onPointerUp={() => ptt(false)}
                onPointerCancel={() => ptt(false)}
                onPointerLeave={() => ptt(false)}
                onBlur={() => ptt(false)}
                onKeyDown={(e) => {
                  if (e.key === " " || e.key === "Enter") {
                    e.preventDefault();
                    if (!e.repeat) ptt(true);
                  }
                }}
                onKeyUp={(e) => {
                  if (e.key === " " || e.key === "Enter") {
                    e.preventDefault();
                    ptt(false);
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
          isOpen={settings}
          onDidDismiss={() => setSettings(false)}
        >
          <IonHeader>
            <IonToolbar>
              <IonTitle>Conversation settings</IonTitle>
              <IonButtons slot="end">
                <IonButton onClick={() => setSettings(false)}>Done</IonButton>
              </IonButtons>
            </IonToolbar>
          </IonHeader>
          <IonContent>
            <div className="client-settings-body">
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
              {bootstrap.config_path !== "ios-client-only" && (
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
            <AudioStatusPanel />
            {error && (
              <p className="client-error" role="alert">
                {error}
              </p>
            )}
          </IonFooter>
        </IonModal>
      </IonPage>
    </IonApp>
  );
}

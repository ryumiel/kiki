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
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import {
  type BootstrapSnapshot,
  type ClientSnapshot,
  clientPtt,
  connectClient,
  endClient,
  selectClientDevice,
  startClient,
} from "../core/deploymentApi";
import { nativeStateObservation } from "../core/nativeStateObservation";
import { nativeClientStore } from "../stores/nativeClientStore";
import { AudioStatusPanel } from "./AudioStatusPanel";
import { ClientTranscript } from "./ClientTranscript";
import { DeploymentSettings } from "./DeploymentSettings";

setupIonicReact();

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
  const held = useRef(false);
  useEffect(() => {
    mounted.current = true;
    nativeStateObservation.setEligible(!document.hidden && document.hasFocus());
    const release = () => {
      if (held.current) {
        held.current = false;
        setPressing(false);
        void clientPtt(false).catch(() => {});
      }
    };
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
    };
  }, []);
  async function run(action: () => Promise<ClientSnapshot>) {
    const current = ++commandId.current;
    try {
      setError(null);
      await action();
    } catch (e) {
      if (mounted.current && current === commandId.current) {
        held.current = false;
        setPressing(false);
        setError(String(e));
      }
    }
  }
  function ptt(pressed: boolean) {
    if (held.current === pressed) return;
    held.current = pressed;
    setPressing(pressed);
    void run(() => clientPtt(pressed));
  }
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
    if (!canTalk && held.current) {
      held.current = false;
      setPressing(false);
      void clientPtt(false).catch(() => {});
    }
  }, [canTalk]);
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
                disabled={!canStart || !!client?.operation_active}
                onClick={() => void run(startClient)}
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
                    ptt(true);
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

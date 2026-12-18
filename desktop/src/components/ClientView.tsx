import {
  IonButton,
  IonItem,
  IonList,
  IonSelect,
  IonSelectOption,
} from "@ionic/react";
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
  changeClientActivity,
  cleanupOwnedEffect,
  discoverRioHosts,
  enableClientAudio,
  endClient,
  pairProtectedRio,
  reserveOwnedEffect,
  restartClientConversation,
  restoreGeneral,
  selectClientDevice,
  selectClientVoice,
  selectLocalIntegrationTarget,
} from "../core/deploymentApi";
import {
  nativeClientProjection,
  nativeStateObservation,
} from "../core/nativeStateObservation";
import { useSettingsSession } from "../core/useSettingsSession";
import { AudioStatusPanel } from "./AudioStatusPanel";
import { CharacterPlayer } from "./CharacterPlayer";
import { ConversationView } from "./ConversationView";
import { conversationDisplay } from "./conversationDisplay";
import { DeploymentSettings } from "./DeploymentSettings";
import { MarkdownInspector } from "./MarkdownInspector";
import { RioActivityControls } from "./RioActivityControls";
import { ConversationPromptSettings } from "./settings/ConversationPromptSettings";
import { HostRioPairing } from "./settings/HostRioPairing";
import { MemoryStartup } from "./settings/MemoryStartup";
import { RioCommandConfirmation } from "./settings/RioCommandConfirmation";

type VoiceIntent = {
  reservation: Promise<string>;
  gesture?: string;
  feedbackId: number;
  source: string | null;
  beginSubmitted: boolean;
  cancelRefresh?: () => void;
  operationGeneration?: number;
};

export type ProtectedConnectActivity = {
  captured?: string;
  isCurrent: () => boolean;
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
    activity?: ProtectedConnectActivity,
  ) => Promise<boolean>;
  retryObservation: () => void;
  clearConnectError: () => void;
}) {
  const { envelope, paused, unavailable } = useSyncExternalStore(
    nativeClientProjection.subscribe,
    nativeClientProjection.getState,
  );
  const connecting = connection.pending;
  const [hidden, setHidden] = useState(() => document.hidden);
  const client = paused ? null : (envelope?.snapshot ?? null);
  // Observation pauses on blur. Native Character polls still validate ownership.
  const snapshot = envelope?.snapshot;
  const protectedEpoch =
    snapshot?.authorized && snapshot.endpoint.startsWith("tls+v3://")
      ? envelope?.identity.connection_id.split(":")[1]
      : undefined;
  const playback =
    desktopFrontend && surfaceVisible && !hidden && !connecting
      ? snapshot
      : null;
  const rioSettingsEpoch = paused ? undefined : protectedEpoch;
  const transcriptSource = attachmentIdentity(envelope);
  const sharedConversation = client?.shared_conversation_id;
  const [endpoint, setEndpoint] = useState<string | null>(null);
  const [pairing, setPairing] = useState(false);
  const activityGeneration = useRef(0);
  const ios = bootstrap.config_path === "ios-client-only";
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
  const detachingV3 = useRef<Set<VoiceIntent> | null>(null);
  const attachedV3 = useRef(false);
  if (client) {
    attachedV3.current =
      (desktopFrontend &&
        (client.endpoint.startsWith("tcp+v3://") ||
          client.endpoint === "managed://local-rio" ||
          client.endpoint === "owned://general-rio")) ||
      ((desktopFrontend || ios) && client.endpoint.startsWith("tls+v3://"));
  }
  const [starting, setStarting] = useState(false);
  const forgetIntent = useCallback(
    (kind: "start" | "press", gesture?: string) => {
      const slot = kind === "start" ? startIntent : pressIntent;
      const intent = slot.current;
      if (!intent || (gesture !== undefined && gesture !== intent.gesture))
        return null;
      slot.current = null;
      intent.cancelRefresh?.();
      if (mounted.current) {
        if (kind === "press") setPressing(false);
        else setStarting(false);
      }
      return intent;
    },
    [],
  );
  const cancelIntent = useCallback(
    (kind: "start" | "press", gesture?: string) => {
      if (detachingV3.current) return Promise.resolve();
      const intent = forgetIntent(kind, gesture);
      if (!intent) return Promise.resolve();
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
    [forgetIntent],
  );
  const releasePress = useCallback(
    (gesture?: string) => {
      const transition = detachingV3.current;
      if (!transition) {
        void cancelIntent("press", gesture);
        return;
      }
      const held = pressIntent.current;
      if (held && (gesture === undefined || held.gesture === gesture))
        transition.add(held);
    },
    [cancelIntent],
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
        const transition = detachingV3.current;
        // A reservation that finishes during detachment never starts media.
        // If Connect fails, settle the unused token on the surviving worker.
        if (transition) {
          transition.add(intent);
          return;
        }
        if (!sourceIsCurrent(source)) {
          void cancelIntent(kind);
          return;
        }
        intent.beginSubmitted = true;
        await beginOwnedEffect(token);
      })
      .then(() => {
        if (
          kind === "start" &&
          slot.current === intent &&
          intent.beginSubmitted
        ) {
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
        const transition = detachingV3.current;
        if (transition) transition.add(intent);
        else void cancelIntent(kind);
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
      releasePress();
    };
    const visibility = () => {
      setHidden(document.hidden);
      if (document.hidden) {
        if (ios) activityGeneration.current++;
        release();
      }
    };
    const pageHide = () => {
      activityGeneration.current++;
    };
    window.addEventListener("blur", release);
    if (ios) window.addEventListener("pagehide", pageHide);
    document.addEventListener("visibilitychange", visibility);
    return () => {
      mounted.current = false;
      commandId.current++;
      activityGeneration.current++;
      window.removeEventListener("blur", release);
      if (ios) window.removeEventListener("pagehide", pageHide);
      document.removeEventListener("visibilitychange", visibility);
      if (!attachedV3.current) {
        release();
        void cancelIntent("start");
      }
    };
  }, [cancelIntent, ios, releasePress]);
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
    action: () => Promise<unknown>,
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
  const canRetryObservation =
    !!unavailable &&
    eligible &&
    !connecting &&
    nativeStateObservation.canRetry();
  const display = conversationDisplay(
    client,
    bootstrap.restart_required,
    eligible,
    {
      connecting,
      pressing,
      starting,
      observation: unavailable ? "unavailable" : paused ? "paused" : undefined,
      canRetryObservation,
    },
  );
  const { mode, restartRequired, canTalk } = display;
  useEffect(() => {
    if (!canTalk) void cancelIntent("press");
  }, [canTalk, cancelIntent]);
  const recovery = (
    <div className="client-recovery" role="status">
      {unavailable ??
        (paused ? "Native state observation paused." : client?.recovery) ??
        "Checking client state…"}
      {canRetryObservation && (
        <IonButton onClick={retryObservation}>Retry</IonButton>
      )}
      {restartRequired && (
        <span> Restart Kiki to apply the saved deployment mode.</span>
      )}
    </div>
  );
  const end = () => {
    if (!attachedV3.current) void cancelIntent("press");
    // Once Begin is submitted, the legacy End owns this click's acknowledgement.
    // Cancel an earlier reservation so a late token cannot dispatch Begin.
    if (!startIntent.current?.beginSubmitted) void cancelIntent("start");
    void run(endClient, { retainAcrossObservationClear: true });
  };
  const foregroundIsCurrent = (generation: number) =>
    mounted.current &&
    !document.hidden &&
    generation === activityGeneration.current;
  async function connect(destination: string, pairingActivity?: string) {
    if (!eligible || connecting || restartRequired || detachingV3.current)
      return;
    if (!ios && destination.trim() === "owned://general-rio") {
      setError(
        "Use Run General Rio → Recover General Rio in the application menu.",
      );
      return;
    }
    commandId.current++;
    setError(null);
    const detach = attachedV3.current;
    const transition = detach ? new Set<VoiceIntent>() : null;
    detachingV3.current = transition;
    const generation = activityGeneration.current;
    const connected = await onConnect(
      destination,
      async () => {
        if (detach) return;
        await Promise.all([cancelIntent("press"), cancelIntent("start")]);
      },
      ios && !destination.startsWith("tcp://")
        ? {
            captured: pairingActivity,
            isCurrent: () => foregroundIsCurrent(generation),
          }
        : undefined,
    );
    if (!transition) return;
    detachingV3.current = null;
    if (connected) {
      forgetIntent("press");
      forgetIntent("start");
    } else {
      for (const [kind, intent] of [
        ["press", pressIntent.current],
        ["start", startIntent.current],
      ] as const) {
        if (intent && transition.has(intent)) void cancelIntent(kind);
      }
    }
  }
  const destination = endpoint ?? client?.endpoint ?? "";
  const audioAttachment = envelope?.identity.rio_attachment_id;
  const canEnableAudio =
    ios &&
    attachedV3.current &&
    eligible &&
    !connecting &&
    client?.authorized &&
    client.service_ready &&
    audioAttachment != null &&
    !(client.input_ready && client.output_ready);
  return (
    <ConversationView
      {...display}
      transcript={envelope?.snapshot.transcript}
      transcriptSource={transcriptSource}
      endpoint={destination}
      eligible={eligible}
      connecting={connecting}
      starting={starting}
      error={error ?? connection.error}
      recovery={recovery}
      audioStatus={
        <>
          {eligible && <AudioStatusPanel />}
          {protectedEpoch &&
            playback?.shared_conversation_id &&
            playback.shared_voice_role === "owner" &&
            playback.operation_active &&
            playback.conversation_mode === "general" && (
              <CharacterPlayer
                interrupting={pressing || !!client?.ptt_pressed}
                key={JSON.stringify([
                  transcriptSource,
                  playback.shared_conversation_id,
                  playback.operation_generation,
                ])}
                epoch={protectedEpoch}
                conversationId={playback.shared_conversation_id}
              />
            )}
        </>
      }
      privateInspector={
        !ios && eligible && rioSettingsEpoch && sharedConversation ? (
          <MarkdownInspector
            key={JSON.stringify([transcriptSource, sharedConversation])}
            epoch={rioSettingsEpoch}
            conversationId={sharedConversation}
          />
        ) : undefined
      }
      activityControls={
        eligible &&
        !connecting &&
        rioSettingsEpoch &&
        sharedConversation &&
        client?.shared_activity ? (
          <RioActivityControls
            key={transcriptSource}
            snapshot={client.shared_activity}
            change={(operation) =>
              run(() =>
                changeClientActivity(
                  rioSettingsEpoch,
                  sharedConversation,
                  operation,
                ),
              )
            }
          />
        ) : undefined
      }
      settings={settings}
      dismissing={dismissing}
      preservePttOnConnect={attachedV3.current && pressIntent.current !== null}
      iosProtectedRio={ios}
      discoverHosts={ios ? discoverRioHosts : undefined}
      pairing={pairing}
      onPair={
        ios
          ? () => {
              if (pairing || connecting || !eligible) return;
              const generation = activityGeneration.current;
              setPairing(true);
              void run(async () => {
                const activity = await pairProtectedRio(destination);
                if (activity && foregroundIsCurrent(generation))
                  await connect(destination, activity);
              }).finally(() => setPairing(false));
            }
          : undefined
      }
      onEnableAudio={
        canEnableAudio
          ? () => void run(() => enableClientAudio(audioAttachment))
          : undefined
      }
      onEndpointChange={setEndpoint}
      onConnect={() => {
        if (!pairing) void connect(destination);
      }}
      onStart={() => {
        if (display.needsGeneralDefinition) {
          if (!rioSettingsEpoch || !client) return;
          setStarting(true);
          void run(() =>
            restoreGeneral(rioSettingsEpoch, client.operation_generation),
          ).finally(() => setStarting(false));
        } else {
          beginIntent("start");
        }
      }}
      onEnd={end}
      onRestartConversation={
        eligible && !connecting && rioSettingsEpoch && sharedConversation
          ? () =>
              void run(() =>
                restartClientConversation(rioSettingsEpoch, sharedConversation),
              )
          : undefined
      }
      onSelectVoice={
        eligible &&
        !connecting &&
        rioSettingsEpoch &&
        sharedConversation &&
        (client?.shared_voice_role === "observer" ||
          client?.shared_voice_role === "paused")
          ? () =>
              void run(() =>
                selectClientVoice(rioSettingsEpoch, sharedConversation),
              )
          : undefined
      }
      onPress={(gesture) => beginIntent("press", gesture)}
      onRelease={releasePress}
      onOpenSettings={() => {
        void cancelIntent("press");
        openSettings();
      }}
      onCloseSettings={() => closeSettings(settings)}
      onDidDismiss={() => {
        setSettings((current) => (current === settings ? null : current));
        setDismissing((current) => (current === settings ? null : current));
      }}
      settingsBody={
        <>
          {desktopFrontend &&
            settings !== null &&
            !dismissing &&
            surfaceVisible &&
            !restartRequired && <MemoryStartup key={rioSettingsEpoch} />}
          {desktopFrontend && (
            <HostRioPairing
              active={
                settings !== null && dismissing !== settings && surfaceVisible
              }
              connect={async (endpoint) => {
                await connect(endpoint);
              }}
            />
          )}
          {settings !== null &&
            !dismissing &&
            surfaceVisible &&
            !restartRequired &&
            rioSettingsEpoch && (
              <RioCommandConfirmation
                key={rioSettingsEpoch}
                epoch={rioSettingsEpoch}
              />
            )}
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
                      kind === "input" ? "selected_input" : "selected_output"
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
                    kind === "input" ? "available_inputs" : "available_outputs"
                  ].map((name) => (
                    <IonSelectOption key={name} value={name}>
                      {client.device_names?.[name] || name}
                    </IonSelectOption>
                  ))}
                </IonSelect>
              </IonItem>
            ))}
          </IonList>
          {bootstrap.config_path === "ios-client-only" ? (
            <p>iOS manages the microphone and playback route on this device.</p>
          ) : !client ? (
            <p>Waiting for this client’s audio devices.</p>
          ) : !restartRequired &&
            !client.operation_active &&
            (!client.available_inputs.length ||
              !client.available_outputs.length) ? (
            <p>
              Use Connect / Recover on the conversation screen to refresh this
              client’s device list. If a device is still missing, check that it
              is connected and enabled on this client.
            </p>
          ) : null}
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
            authorization: {client?.authorized ? "authorized" : "unavailable"}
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
              Fallon departure training. Start, then hold PTT and say “Begin the
              drill”. Request help or review at any time; End discards the
              drill. No Core or DCS actions.
            </p>
          ) : mode === "general" ? (
            <p>
              General conversation has no action tools and does not require Core
              or DCS.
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
          {desktopFrontend && view?.presentation && (
            <ConversationPromptSettings
              key={view.presentation}
              session={view.presentation}
            />
          )}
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
              <p>
                Open Kiki Integration for cockpit audio, PTT and VR settings.
              </p>
            </section>
          )}
          {!desktopFrontend && bootstrap.config_path !== "ios-client-only" && (
            <DeploymentSettings bootstrap={bootstrap} onChange={onBootstrap} />
          )}
          <p>
            Core and Rio runtime controls, patching, local capture, VR and
            intent testing are unavailable in Rio client mode.
          </p>
        </>
      }
    />
  );
}

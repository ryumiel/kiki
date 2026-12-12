import {
  IonApp,
  IonBadge,
  IonButton,
  IonButtons,
  IonContent,
  IonFooter,
  IonHeader,
  IonModal,
  IonPage,
  IonTitle,
  IonToolbar,
  setupIonicReact,
} from "@ionic/react";
import "@ionic/react/css/core.css";
import "./ClientView.css";
import type { ReactNode } from "react";
import type { ClientSnapshot } from "../contracts/ClientSnapshot";
import type { RioHost } from "../core/deploymentApi";
import { ClientTranscript } from "./ClientTranscript";
import type { ConversationDisplay } from "./conversationDisplay";
import { RioHostDiscovery } from "./RioHostDiscovery";

setupIonicReact();

export type ConversationViewProps = ConversationDisplay & {
  transcript: ClientSnapshot["transcript"] | undefined;
  transcriptSource: string | null;
  endpoint: string;
  eligible: boolean;
  connecting: boolean;
  starting: boolean;
  error: string | null;
  recovery: ReactNode;
  audioStatus?: ReactNode;
  activityControls?: ReactNode;
  privateInspector?: ReactNode;
  settingsBody: ReactNode;
  settings: number | null;
  dismissing: number | null;
  preservePttOnConnect?: boolean;
  iosProtectedRio?: boolean;
  pairing?: boolean;
  onPair?: () => void;
  discoverHosts?: () => Promise<RioHost[]>;
  onEnableAudio?: () => void;
  onEndpointChange: (endpoint: string) => void;
  onConnect: () => void;
  onStart: () => void;
  onEnd: () => void;
  onRestartConversation?: () => void;
  onSelectVoice?: () => void;
  onPress: (gesture: string) => void;
  onRelease: (gesture?: string) => void;
  onOpenSettings: () => void;
  onCloseSettings: () => void;
  onDidDismiss: () => void;
};

/** Presentation and DOM intent dispatch only; the host owns admission and lifetime. */
export function ConversationView({
  transcript,
  transcriptSource,
  endpoint,
  eligible,
  connecting,
  starting,
  error,
  recovery,
  audioStatus,
  activityControls,
  privateInspector,
  settingsBody,
  settings,
  dismissing,
  preservePttOnConnect,
  iosProtectedRio,
  pairing,
  onPair,
  discoverHosts,
  onEnableAudio,
  onEndpointChange,
  onConnect,
  onStart,
  onEnd,
  onRestartConversation,
  onSelectVoice,
  onPress,
  onRelease,
  onOpenSettings,
  onCloseSettings,
  onDidDismiss,
  canStart,
  needsGeneralDefinition,
  canTalk,
  transmitting,
  requesting,
  controlHint,
  status,
  modeLabel,
  sessionGuidance,
  restartRequired,
}: ConversationViewProps) {
  return (
    <IonApp className="client-shell">
      <IonPage>
        <IonHeader>
          <IonToolbar>
            <IonTitle>
              <h1 className="client-title">Rio client</h1>
            </IonTitle>
            <IonButtons slot="end">
              <IonButton onClick={onOpenSettings}>Settings</IonButton>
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
              onConnect();
            }}
          >
            <label htmlFor="rio-endpoint">Rio Host</label>
            <input
              id="rio-endpoint"
              aria-describedby="rio-endpoint-help"
              type="text"
              inputMode="url"
              autoCapitalize="none"
              autoCorrect="off"
              spellCheck={false}
              maxLength={256}
              placeholder={
                iosProtectedRio
                  ? "192.168.1.20:7202"
                  : "tcp://192.168.1.20:7202"
              }
              value={endpoint}
              onChange={(event) => onEndpointChange(event.target.value)}
            />
            <IonButton
              type="submit"
              disabled={!eligible || connecting || pairing || !!restartRequired}
              onMouseDown={(event) => {
                if (preservePttOnConnect) event.preventDefault();
              }}
            >
              {connecting ? "Connecting…" : "Connect / Recover"}
            </IonButton>
            {onPair && (
              <>
                <span>
                  Pairing grants access to all feedback reports on the selected
                  Rio.
                </span>
                <IonButton
                  type="button"
                  fill="outline"
                  disabled={
                    !eligible || connecting || pairing || !endpoint.trim()
                  }
                  onClick={onPair}
                >
                  {pairing ? "Pairing…" : "Pair with Rio"}
                </IonButton>
              </>
            )}
            {discoverHosts && (
              <RioHostDiscovery
                apple
                browse={discoverHosts}
                disabled={
                  !eligible || connecting || pairing || !!restartRequired
                }
                onSelect={onEndpointChange}
              />
            )}
            <small id="rio-endpoint-help">
              Enter the address of the host running Rio.
            </small>
          </form>
          {recovery}
          {audioStatus}
          {error && (
            <p className="client-error" role="alert">
              {error}
            </p>
          )}
        </IonHeader>
        <ClientTranscript
          key={transcriptSource ?? "unobserved"}
          entries={transcript}
        />
        <IonFooter>
          <div className="client-controls">
            {activityControls}
            {privateInspector}
            <div className="client-session-controls">
              {onEnableAudio && (
                <IonButton fill="outline" onClick={onEnableAudio}>
                  Enable audio
                </IonButton>
              )}
              <IonButton fill="outline" disabled={!canStart} onClick={onStart}>
                {needsGeneralDefinition
                  ? starting
                    ? "Restoring…"
                    : "Restore General"
                  : starting
                    ? "Starting…"
                    : "Start"}
              </IonButton>
              <IonButton fill="outline" disabled={connecting} onClick={onEnd}>
                End
              </IonButton>
              {onRestartConversation && (
                <IonButton fill="outline" onClick={onRestartConversation}>
                  Restart conversation
                </IonButton>
              )}
              {onSelectVoice && (
                <IonButton fill="outline" onClick={onSelectVoice}>
                  Use voice here
                </IonButton>
              )}
              <IonButton
                className={`client-ptt ${transmitting ? "client-transmitting" : ""}`}
                aria-label="PTT"
                // Ionic forwards dynamic ARIA attributes from string props.
                aria-pressed={transmitting ? "true" : "false"}
                disabled={!canTalk && !preservePttOnConnect}
                onPointerDown={(e) => {
                  if (canTalk) onPress(`pointer:${e.pointerId}`);
                }}
                onPointerUp={(e) => void onRelease(`pointer:${e.pointerId}`)}
                onPointerCancel={(e) =>
                  void onRelease(`pointer:${e.pointerId}`)
                }
                onPointerLeave={(e) => void onRelease(`pointer:${e.pointerId}`)}
                onBlur={() => void onRelease()}
                onKeyDown={(e) => {
                  if (e.key === " " || e.key === "Enter") {
                    e.preventDefault();
                    if (canTalk && !e.repeat) onPress(`key:${e.key}`);
                  }
                }}
                onKeyUp={(e) => {
                  if (e.key === " " || e.key === "Enter") {
                    e.preventDefault();
                    void onRelease(`key:${e.key}`);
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
            {sessionGuidance && (
              <div className="client-session-guidance">{sessionGuidance}</div>
            )}
            <div className="client-control-hint">{controlHint}</div>
          </div>
        </IonFooter>
        <IonModal
          className="client-shell client-settings"
          aria-label="Conversation settings"
          key={settings ?? "settings-closed"}
          isOpen={settings !== null && dismissing !== settings}
          onWillDismiss={onCloseSettings}
          onDidDismiss={onDidDismiss}
        >
          <IonHeader>
            <IonToolbar>
              <IonTitle>Conversation settings</IonTitle>
              <IonButtons slot="end">
                <IonButton onClick={onCloseSettings}>Done</IonButton>
              </IonButtons>
            </IonToolbar>
          </IonHeader>
          <IonContent>
            <div className="client-settings-body">{settingsBody}</div>
          </IonContent>
          <IonFooter>
            {recovery}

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

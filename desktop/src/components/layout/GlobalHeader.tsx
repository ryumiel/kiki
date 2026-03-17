import type React from "react";
import { useRef } from "react";
import { useUiStore } from "../../stores/uiStore";
import { useWorldStore } from "../../stores/worldStore";

export const GlobalHeader: React.FC = () => {
  const coreState = useWorldStore((s) => s.coreState);
  const coreConnected = useWorldStore((s) => s.coreConnected);
  const reconnecting = useWorldStore((s) => s.reconnecting);
  const reconnectAttempt = useWorldStore((s) => s.reconnectAttempt);
  const retryNow = useWorldStore((s) => s.retryNow);
  const appVersion = useUiStore((s) => s.appVersion);
  const appMode = useUiStore((s) => s.appMode);

  const dcsConnected = coreState?.status?.dcsBios?.connected ?? false;
  const vaicomConnected = coreState?.status?.vaicomState?.connected ?? false;
  const agentConnected = coreState?.status?.agent?.connected ?? false;

  const wasCoreSeen = useRef(false);
  const wasDcsSeen = useRef(false);
  const wasVaicomSeen = useRef(false);
  const wasAgentSeen = useRef(false);

  if (coreConnected) wasCoreSeen.current = true;
  if (dcsConnected) wasDcsSeen.current = true;
  if (vaicomConnected) wasVaicomSeen.current = true;
  if (agentConnected) wasAgentSeen.current = true;

  const corePill = coreConnected
    ? "ok"
    : wasCoreSeen.current
      ? "error"
      : "waiting";
  const dcsPill = dcsConnected
    ? "ok"
    : wasDcsSeen.current
      ? "error"
      : "waiting";
  const vaicomPill = vaicomConnected
    ? "ok"
    : wasVaicomSeen.current
      ? "warning"
      : "waiting";
  const agentPill = agentConnected
    ? "ok"
    : wasAgentSeen.current
      ? "error"
      : "waiting";

  const coreLabel = coreConnected ? "OK" : wasCoreSeen.current ? "ERR" : "...";
  const dcsLabel = dcsConnected ? "OK" : wasDcsSeen.current ? "ERR" : "...";
  const vaicomLabel = vaicomConnected
    ? "OK"
    : wasVaicomSeen.current
      ? "LOST"
      : "...";
  const agentLabel = agentConnected
    ? "OK"
    : wasAgentSeen.current
      ? "ERR"
      : "...";

  return (
    <>
      <header className="global-header">
        <div className="header-brand">
          <h1>Kiki</h1>
          {appVersion && <span className="version-tag">v{appVersion}</span>}
          {appMode === "dev" && <span className="dev-badge">DEV</span>}
        </div>
        <div className="header-status-pills">
          <div className={`status-pill ${corePill}`}>Core: {coreLabel}</div>
          <div className={`status-pill ${dcsPill}`}>DCS: {dcsLabel}</div>
          <div className={`status-pill ${vaicomPill}`}>
            VAICOM: {vaicomLabel}
          </div>
          <div className={`status-pill ${agentPill}`}>Agent: {agentLabel}</div>
        </div>
      </header>
      {reconnecting && (
        <div className="reconnecting-banner" role="alert" aria-live="assertive">
          <span className="reconnecting-message">
            Reconnecting... (attempt {reconnectAttempt})
          </span>
          <button
            className="reconnecting-retry-btn"
            onClick={retryNow}
            type="button"
          >
            Retry Now
          </button>
        </div>
      )}
    </>
  );
};

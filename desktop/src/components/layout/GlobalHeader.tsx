import type React from "react";
import { useRef } from "react";
import { useConnectionStore } from "../../stores/connectionStore";
import { useConnectivityStore } from "../../stores/connectivityStore";
import { useUiStore } from "../../stores/uiStore";

export const GlobalHeader: React.FC = () => {
  const coreConnected = useConnectionStore((s) => s.coreConnected);
  const reconnecting = useConnectionStore((s) => s.reconnecting);
  const reconnectAttempt = useConnectionStore((s) => s.reconnectAttempt);
  const retryNow = useConnectionStore((s) => s.retryNow);
  const connectivity = useConnectivityStore((s) => s.connectivity);
  const appVersion = useUiStore((s) => s.appVersion);
  const appMode = useUiStore((s) => s.appMode);

  const dcsConnected = connectivity?.dcs_bios?.connected ?? false;
  const vaicomConnected = connectivity?.vaicom_state?.connected ?? false;
  const rioConnected = connectivity?.rio?.connected ?? false;

  const wasCoreSeen = useRef(false);
  const wasDcsSeen = useRef(false);
  const wasVaicomSeen = useRef(false);
  const wasRioSeen = useRef(false);

  if (coreConnected) wasCoreSeen.current = true;
  if (dcsConnected) wasDcsSeen.current = true;
  if (vaicomConnected) wasVaicomSeen.current = true;
  if (rioConnected) wasRioSeen.current = true;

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
  const rioPill = rioConnected
    ? "ok"
    : wasRioSeen.current
      ? "error"
      : "waiting";

  const coreLabel = coreConnected ? "OK" : wasCoreSeen.current ? "ERR" : "...";
  const dcsLabel = dcsConnected ? "OK" : wasDcsSeen.current ? "ERR" : "...";
  const vaicomLabel = vaicomConnected
    ? "OK"
    : wasVaicomSeen.current
      ? "LOST"
      : "...";
  const rioLabel = rioConnected ? "OK" : wasRioSeen.current ? "ERR" : "...";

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
          <div className={`status-pill ${rioPill}`}>Rio: {rioLabel}</div>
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

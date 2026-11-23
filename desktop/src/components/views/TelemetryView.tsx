import type React from "react";
import { useConnectionStore } from "../../stores/connectionStore";
import { useWorldStore } from "../../stores/worldStore";

interface TelemetryViewProps {
  openStateViewer: () => void;
  copyStateToClipboard: () => void;
  copyFeedback: string;
}

export const TelemetryView: React.FC<TelemetryViewProps> = ({
  openStateViewer,
  copyStateToClipboard,
  copyFeedback,
}) => {
  const coreState = useWorldStore((s) => s.coreState);
  const coreConnected = useConnectionStore((s) => s.coreConnected);
  const unavailableMessage = coreConnected
    ? "Waiting for the first Core state."
    : "Core API disconnected.";
  return (
    <div className="tab-content status-tab">
      <div className="panel state-panel">
        <h2>Core State Inspector</h2>
        {coreConnected && coreState ? (
          <div className="core-state-grid">
            <div className="state-row">
              <span className="key">DCS:</span>
              <span
                className={`val ${coreState.status?.dcs_bios?.connected ? "ok" : "error"}`}
              >
                {coreState.status?.dcs_bios?.connected
                  ? "Connected"
                  : "Disconnected"}
              </span>
            </div>
            <div className="state-row">
              <span className="key">VAICOM:</span>
              <span
                className={`val ${coreState.status?.vaicom_state?.connected ? "ok" : "warning"}`}
              >
                {coreState.status?.vaicom_state?.connected
                  ? "Connected"
                  : "Disconnected"}
              </span>
            </div>
            <div className="state-row">
              <span className="key">Rio:</span>
              <span
                className={`val ${coreState.status?.rio?.connected ? "ok" : "error"}`}
              >
                {coreState.status?.rio?.connected
                  ? "Connected"
                  : "Disconnected"}
              </span>
            </div>
          </div>
        ) : (
          <p className="placeholder">{unavailableMessage}</p>
        )}
      </div>

      <div className="panel">
        <h2>Raw State Data</h2>
        {coreConnected && coreState ? (
          <div className="core-state-actions">
            <button
              type="button"
              className="control-btn"
              onClick={openStateViewer}
            >
              View State
            </button>
            <button
              type="button"
              className="control-btn"
              onClick={copyStateToClipboard}
            >
              {copyFeedback}
            </button>
          </div>
        ) : (
          <p className="placeholder">{unavailableMessage}</p>
        )}
      </div>
    </div>
  );
};

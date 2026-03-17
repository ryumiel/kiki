import type React from "react";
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
  const coreConnected = useWorldStore((s) => s.coreConnected);
  return (
    <div className="tab-content status-tab">
      <div className="panel state-panel">
        <h2>Core State Inspector</h2>
        {coreConnected && coreState ? (
          <div className="core-state-grid">
            <div className="state-row">
              <span className="key">DCS:</span>
              <span
                className={`val ${coreState.status?.dcsBios?.connected ? "ok" : "error"}`}
              >
                {coreState.status?.dcsBios?.connected
                  ? "Connected"
                  : "Disconnected"}
              </span>
            </div>
            <div className="state-row">
              <span className="key">VAICOM:</span>
              <span
                className={`val ${coreState.status?.vaicomState?.connected ? "ok" : "warning"}`}
              >
                {coreState.status?.vaicomState?.connected
                  ? "Connected"
                  : "Disconnected"}
              </span>
            </div>
            <div className="state-row">
              <span className="key">Agent:</span>
              <span
                className={`val ${coreState.status?.agent?.connected ? "ok" : "error"}`}
              >
                {coreState.status?.agent?.connected
                  ? "Connected"
                  : "Disconnected"}
              </span>
            </div>
          </div>
        ) : (
          <p className="placeholder">Core API disconnected.</p>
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
          <p className="placeholder">Core API disconnected.</p>
        )}
      </div>
    </div>
  );
};

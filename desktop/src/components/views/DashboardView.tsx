import type React from "react";
import * as processApi from "../../core/processApi";
import { asRecord } from "../../lib/state-viewer-utils";
import { getNextMsgId } from "../../lib/transcript-dedup";
import { useSessionStore } from "../../stores/sessionStore";
import { useWorldStore } from "../../stores/worldStore";

export const DashboardView: React.FC = () => {
  const coreState = useWorldStore((s) => s.coreState);
  const coreConnected = useWorldStore((s) => s.coreConnected);
  const processStatus = useWorldStore((s) => s.processStatus);
  const addMessage = useSessionStore((s) => s.addMessage);

  const dcsConnected = coreState?.status?.dcsBios?.connected ?? false;
  const vaicomConnected = coreState?.status?.vaicomState?.connected ?? false;
  const dcsStatusLabel = coreConnected
    ? dcsConnected
      ? "Connected"
      : "Disconnected"
    : "Unknown";
  const dcsStatusClass = coreConnected
    ? dcsConnected
      ? "ok"
      : "error"
    : "warning";
  const vaicomStatusLabel = coreConnected
    ? vaicomConnected
      ? "Connected"
      : "Disconnected"
    : "Unknown";
  const vaicomStatusClass = coreConnected
    ? vaicomConnected
      ? "ok"
      : "error"
    : "warning";
  const agentConnected = coreState?.status?.agent?.connected ?? false;
  const agentStatusLabel = coreConnected
    ? agentConnected
      ? "Connected"
      : "Disconnected"
    : "Unknown";
  const agentStatusClass = coreConnected
    ? agentConnected
      ? "ok"
      : "error"
    : "warning";

  const formatUptime = (seconds: number) => {
    const h = Math.floor(seconds / 3600);
    const m = Math.floor((seconds % 3600) / 60);
    const s = seconds % 60;
    if (h > 0) return `${h}h ${m}m ${s}s`;
    return `${m}m ${s}s`;
  };

  const renderCoreServiceRow = () => {
    const proc = processStatus.find((p) => p.name === "Core");
    let statusText = "Running (in-process)";
    let statusClass = "ok";

    if (proc) {
      if (typeof proc.state === "string") {
        if (proc.state === "Running") {
          statusText = "Running (in-process)";
          statusClass = "ok";
        } else if (proc.state === "Stopped") {
          statusText = "Stopped";
          statusClass = "warning";
        } else if (proc.state === "Starting") {
          statusText = "Starting...";
          statusClass = "warning";
        } else if (proc.state === "Stopping") {
          statusText = "Stopping...";
          statusClass = "warning";
        }
      } else if ("Failed" in proc.state) {
        statusText = `Failed: ${proc.state.Failed}`;
        statusClass = "error";
      }
    }

    return (
      <div className="process-item">
        <div className="process-details">
          <span className="label">Core Service</span>
          <div className="status-line">
            <span className={`value ${statusClass}`}>{statusText}</span>
            {proc?.pid ? <span className="meta">PID: {proc.pid}</span> : null}
            {proc?.uptime_seconds ? (
              <span className="meta">
                Up: {formatUptime(proc.uptime_seconds)}
              </span>
            ) : null}
          </div>
        </div>
        <div className="process-controls">
          <span className="info-text">No controls (in-process)</span>
        </div>
      </div>
    );
  };

  const controls = asRecord(coreState?.controls);
  const weightOnWheels = controls?.weight_on_wheels;

  return (
    <div className="tab-content status-tab">
      <div className="panel status-panel">
        <h2>System Status</h2>
        <div className="status-grid">
          <div className="status-item">
            <span className="label">DCS Connection</span>
            <span className={`value ${dcsStatusClass}`}>{dcsStatusLabel}</span>
          </div>
          <div className="status-item">
            <span className="label">Core HTTP API</span>
            <span className={`value ${coreConnected ? "ok" : "error"}`}>
              {coreConnected ? "Connected" : "Disconnected"}
            </span>
          </div>
          <div className="status-item">
            <span className="label">VAICOM</span>
            <span className={`value ${vaicomStatusClass}`}>
              {vaicomStatusLabel}
            </span>
          </div>
          {coreState?.snapshot?.phase && (
            <div className="status-item">
              <span className="label">Flight Phase</span>
              <span className="value">
                {coreState.snapshot.phase}
                {coreState.snapshot.phase_confidence !== undefined &&
                coreState.snapshot.phase_confidence !== null
                  ? ` (${(coreState.snapshot.phase_confidence * 100).toFixed(0)}%)`
                  : ""}
              </span>
            </div>
          )}
          {coreState?.snapshot?.kinematics &&
            coreState.snapshot.kinematics.ias_kts != null && (
              <div className="status-item">
                <span className="label">Airspeed</span>
                <span className="value">
                  {coreState.snapshot.kinematics.ias_kts?.toFixed(1)} kts
                </span>
              </div>
            )}
          {coreState?.snapshot?.kinematics &&
            coreState.snapshot.kinematics.altitude_ft != null && (
              <div className="status-item">
                <span className="label">Altitude</span>
                <span className="value">
                  {coreState.snapshot.kinematics.altitude_ft?.toFixed(0)} ft
                </span>
              </div>
            )}
          {coreState && typeof coreState.power_state === "string" && (
            <div className="status-item">
              <span className="label">Power State</span>
              <span className="value">{coreState.power_state}</span>
            </div>
          )}
          {weightOnWheels != null && (
            <div className="status-item">
              <span className="label">Weight on Wheels</span>
              <span className={`value ${weightOnWheels ? "ok" : "warning"}`}>
                {weightOnWheels ? "On Ground" : "Airborne"}
              </span>
            </div>
          )}
        </div>
      </div>

      <div className="panel services-panel">
        <h2>Services</h2>
        <div className="process-list">
          {renderCoreServiceRow()}
          <div className="process-item">
            <div className="process-details">
              <span className="label">Agent Service</span>
              <div className="status-line">
                <span className={`value ${agentStatusClass}`}>
                  {agentStatusLabel}
                </span>
              </div>
            </div>
            <div className="process-controls">
              <button
                type="button"
                className="control-btn start"
                onClick={async () => {
                  try {
                    await processApi.startAgent();
                  } catch (e) {
                    console.error("Failed to start agent:", e);
                    addMessage({
                      id: getNextMsgId(),
                      timestamp: Date.now(),
                      speaker: "System",
                      text: `Agent start failed: ${e}`,
                      isFinal: true,
                    });
                  }
                }}
              >
                Start
              </button>
              <button
                type="button"
                className="control-btn stop"
                onClick={async () => {
                  try {
                    await processApi.stopAgent();
                  } catch (e) {
                    console.error("Failed to stop agent:", e);
                  }
                }}
              >
                Stop
              </button>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
};

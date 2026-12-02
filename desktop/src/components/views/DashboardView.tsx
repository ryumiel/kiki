import type React from "react";
import { create, useStore } from "zustand";
import { normalizeCommandError } from "../../core/invoke";
import * as processApi from "../../core/processApi";
import { getNextMsgId } from "../../lib/transcript-dedup";
import { useConnectionStore } from "../../stores/connectionStore";
import { useConnectivityStore } from "../../stores/connectivityStore";
import { useFlightStore } from "../../stores/flightStore";
import { useSessionStore } from "../../stores/sessionStore";
import { useWorldStore } from "../../stores/worldStore";
import { useSettingsNavigation } from "../settings/SettingsNavigation";
import {
  RioProviderStatus,
  runRioServiceAction,
  useRioController,
} from "./RioProviderControls";

type RioOperation = "start" | "stop" | "restart";
type RioRequest = { operation: RioOperation } & (
  | { status: "pending" | "accepted" }
  | { status: "failed"; reason: string }
);

// Dashboard unmounts during tab navigation. Keep its request feedback across visits.
const useRioRequest = create<{ request: RioRequest | null }>(() => ({
  request: null,
}));

async function requestRio(
  operation: RioOperation,
  controller: ReturnType<typeof useRioController>,
) {
  if (useRioRequest.getState().request?.status === "pending") return;

  const request: RioRequest = { operation, status: "pending" };
  controller.getState().invalidateRead();
  useRioRequest.setState({ request });

  let result: RioRequest;
  try {
    if (operation === "stop") await processApi.stopRio();
    else await runRioServiceAction(controller, operation);
    result = { operation, status: "accepted" };
  } catch (error) {
    const reason = normalizeCommandError(error).message || "Unknown error";
    result = { operation, status: "failed", reason };
    useSessionStore.getState().addMessage({
      id: getNextMsgId(),
      timestamp: Date.now(),
      speaker: "System",
      text: `Rio ${operation} failed: ${reason}`,
      isFinal: true,
    });
  }

  void controller.getState().refresh();
  useRioRequest.setState((current) =>
    current.request === request ? { request: result } : current,
  );
}

export const DashboardView: React.FC = () => {
  const coreState = useWorldStore((s) => s.coreState);
  const coreConnected = useConnectionStore((s) => s.coreConnected);
  const connectivity = useConnectivityStore((s) => s.connectivity);
  const processStatus = useConnectivityStore((s) => s.processStatus);
  const flightContext = useFlightStore((s) => s.flightContext);
  const navigation = useSettingsNavigation();
  const rioRequest = useRioRequest((s) => s.request);
  const controller = useRioController();
  const rioProcess = useStore(controller, (s) => s.displayed);
  const rioServiceState = rioProcess?.state ?? "Unknown";
  const linuxDashboard = /^Linux/i.test(navigator.platform);
  const rioRequestPending = rioRequest?.status === "pending";

  const dcsConnected = connectivity?.dcs_bios?.connected ?? false;
  const vaicomConnected = connectivity?.vaicom_state?.connected ?? false;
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
  const rioConnected = connectivity?.rio?.connected ?? false;
  const rioStatusLabel = coreConnected
    ? rioConnected
      ? "Connected"
      : "Disconnected"
    : "Unknown";
  const rioStatusClass = coreConnected
    ? rioConnected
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
    let statusText = "Embedded (no process state reported)";
    let statusClass = "warning";

    if (proc) {
      if (typeof proc.state === "string") {
        if (proc.state === "Running") {
          statusText = "Running";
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
          <span className="info-text">No controls</span>
        </div>
      </div>
    );
  };

  const wowNose = coreState?.bios?.EXT_WOW_NOSE;
  const wowLeft = coreState?.bios?.EXT_WOW_LEFT;
  const wowRight = coreState?.bios?.EXT_WOW_RIGHT;
  const weightOnWheels =
    typeof wowNose === "boolean" &&
    typeof wowLeft === "boolean" &&
    typeof wowRight === "boolean"
      ? wowNose || wowLeft || wowRight
      : undefined;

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
          {flightContext?.phase && (
            <div className="status-item">
              <span className="label">Flight Phase</span>
              <span className="value">
                {flightContext.phase}
                {flightContext.phase_confidence !== undefined &&
                flightContext.phase_confidence !== null
                  ? ` (${(flightContext.phase_confidence * 100).toFixed(0)}%)`
                  : ""}
              </span>
            </div>
          )}
          {flightContext?.ias_kts != null && (
            <div className="status-item">
              <span className="label">Airspeed</span>
              <span className="value">
                {flightContext.ias_kts.toFixed(1)} kts
              </span>
            </div>
          )}
          {flightContext?.altitude_ft != null && (
            <div className="status-item">
              <span className="label">Altitude</span>
              <span className="value">
                {flightContext.altitude_ft.toFixed(0)} ft
              </span>
            </div>
          )}
          {flightContext?.power_state &&
            typeof flightContext.power_state === "string" && (
              <div className="status-item">
                <span className="label">Power State</span>
                <span className="value">{flightContext.power_state}</span>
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
              <span className="label">Rio</span>
              <span>
                Service ·{" "}
                {typeof rioServiceState === "string"
                  ? rioServiceState
                  : `Failed: ${rioServiceState.Failed}`}
              </span>
              <div className="status-line">
                <span className={`value ${rioStatusClass}`}>
                  Core connection · {rioStatusLabel}
                </span>
              </div>
              <RioProviderStatus configure />
            </div>
            <div className="process-details">
              <div className="process-controls">
                <button
                  type="button"
                  className="control-btn start"
                  disabled={linuxDashboard || rioRequestPending}
                  onClick={() => void requestRio("start", controller)}
                >
                  Start
                </button>
                <button
                  type="button"
                  className="control-btn stop"
                  disabled={rioRequestPending}
                  onClick={() => void requestRio("stop", controller)}
                >
                  Stop
                </button>
                {(linuxDashboard || navigation?.ProviderControls) && (
                  <button
                    type="button"
                    className="control-btn"
                    disabled={
                      linuxDashboard ||
                      rioRequestPending ||
                      rioServiceState !== "Running"
                    }
                    onClick={() => void requestRio("restart", controller)}
                  >
                    Restart Rio
                  </button>
                )}
              </div>
              {linuxDashboard && (
                <p>
                  Starting or restarting Rio from Dashboard is unsupported on
                  Linux.
                </p>
              )}
              <div role="status">
                {rioRequest?.status === "pending" &&
                  `Rio ${rioRequest.operation} request pending…`}
                {rioRequest?.status === "accepted" &&
                  `Rio ${rioRequest.operation} request accepted.`}
              </div>
              {rioRequest?.status === "failed" && (
                <div role="alert" className="value error">
                  Rio {rioRequest.operation} failed: {rioRequest.reason}
                </div>
              )}
            </div>
          </div>
        </div>
      </div>
    </div>
  );
};

import type React from "react";
import { useEffect, useMemo, useState } from "react";
import { getVrHealth, type VrHealthStatus } from "../../core/vrApi";
import { useConnectionStore } from "../../stores/connectionStore";
import { useConnectivityStore } from "../../stores/connectivityStore";
import { useFlightStore } from "../../stores/flightStore";

interface CheckItem {
  label: string;
  ok: boolean;
  detail: string;
}

/**
 * View D: System Health — pre-flight checklist with red/green indicators.
 * Uses push-event store data instead of polling.
 */
export const SystemHealthView: React.FC = () => {
  const coreConnected = useConnectionStore((s) => s.coreConnected);
  const hydratedOnce = useConnectionStore((s) => s.hydratedOnce);
  const connectivity = useConnectivityStore((s) => s.connectivity);
  const processStatus = useConnectivityStore((s) => s.processStatus);
  const pttState = useFlightStore((s) => s.pttState);
  const audioHealth = useFlightStore((s) => s.audioHealth);
  const [vrHealth, setVrHealth] = useState<VrHealthStatus | null>(null);

  useEffect(() => {
    let cancelled = false;
    const poll = async () => {
      try {
        const status = await getVrHealth();
        if (!cancelled) setVrHealth(status);
      } catch {
        // VR health unavailable (non-Windows or command not registered)
      }
    };
    poll();
    const id = setInterval(poll, 2000);
    return () => {
      cancelled = true;
      clearInterval(id);
    };
  }, []);

  const checks = useMemo<CheckItem[]>(() => {
    const items: CheckItem[] = [];

    // Core API reachable
    items.push({
      label: "Core API",
      ok: coreConnected,
      detail: coreConnected ? "Connected" : "Unreachable",
    });

    // DCS-BIOS connection
    const dcsConnected = connectivity?.dcs_bios?.connected ?? false;
    items.push({
      label: "DCS-BIOS",
      ok: dcsConnected,
      detail: dcsConnected ? "Connected" : "Disconnected",
    });

    // VAICOM connection
    const vaicomConnected = connectivity?.vaicom_state?.connected ?? false;
    items.push({
      label: "VAICOM",
      ok: vaicomConnected,
      detail: vaicomConnected ? "Connected" : "Disconnected",
    });

    // Rio
    const rioConnected = connectivity?.rio?.connected ?? false;
    items.push({
      label: "Rio",
      ok: rioConnected,
      detail: rioConnected ? "Connected" : "Disconnected",
    });

    // Audio capture
    const audioRunning = audioHealth?.is_running ?? false;
    items.push({
      label: "Audio Capture",
      ok: audioRunning,
      detail: audioRunning
        ? `Running — ${audioHealth?.device_name ?? "unknown device"}`
        : "Not running",
    });

    // Audio level — ok if RMS > 0 while capture is active
    const captureActive = audioHealth?.capture_active ?? false;
    const rmsOk = !captureActive || (audioHealth?.rms_level ?? 0) > 0;
    items.push({
      label: "Audio Level",
      ok: rmsOk,
      detail: captureActive
        ? rmsOk
          ? `RMS ${((audioHealth?.rms_level ?? 0) * 100).toFixed(1)}%`
          : "No signal detected"
        : "Capture inactive",
    });

    // Audio drops — ok if no drain chunks dropped
    const dropsOk = (audioHealth?.dropped_drain_chunks ?? 0) === 0;
    items.push({
      label: "Audio Drops",
      ok: dropsOk,
      detail: dropsOk
        ? "No drops"
        : `${audioHealth?.dropped_drain_chunks} chunk(s) dropped`,
    });

    // PTT bindings
    const hasAnyBinding = pttState
      ? Object.values(pttState.bindings).some((b) => b != null)
      : false;
    items.push({
      label: "PTT Bindings",
      ok: hasAnyBinding,
      detail: hasAnyBinding
        ? "At least one slot bound"
        : "No PTT bindings configured",
    });

    // Process health — check each registered process
    for (const proc of processStatus) {
      const isRunning =
        proc.state === "Running" ||
        (proc.name === "Core" && typeof proc.state === "string");
      const hasFailed =
        typeof proc.state === "object" && "Failed" in proc.state;
      items.push({
        label: `Process: ${proc.name}`,
        ok: isRunning && !hasFailed,
        detail: hasFailed
          ? `Failed: ${(proc.state as { Failed: string }).Failed}`
          : typeof proc.state === "string"
            ? proc.state
            : "Unknown",
      });
    }

    // VR overlay producer (Rust compositor)
    if (vrHealth !== null) {
      items.push({
        label: "VR Compositor",
        ok: vrHealth.producer_alive,
        detail: vrHealth.producer_alive ? "Active" : "Not active",
      });

      // VR overlay consumer (C++ OpenXR layer)
      items.push({
        label: "VR Overlay Renderer",
        ok: vrHealth.consumer_liveness_known ? vrHealth.consumer_alive : true,
        detail: vrHealth.consumer_liveness_known
          ? vrHealth.consumer_alive
            ? "Connected"
            : "Not connected"
          : "Liveness telemetry unavailable in Protocol v4",
      });
    }

    return items;
  }, [
    coreConnected,
    connectivity,
    processStatus,
    pttState,
    audioHealth,
    vrHealth,
  ]);

  const loading = !hydratedOnce && !coreConnected;
  const allOk = checks.length > 0 && checks.every((c) => c.ok);
  const failCount = checks.filter((c) => !c.ok).length;

  return (
    <div className="tab-content system-health-tab">
      <div className="panel">
        <h2>Pre-Flight Checklist</h2>
        <div className="system-health-summary">
          <span className={`system-health-badge ${allOk ? "ok" : "error"}`}>
            {loading
              ? "Waiting for data..."
              : allOk
                ? "All Systems Go"
                : `${failCount} issue${failCount !== 1 ? "s" : ""} detected`}
          </span>
        </div>
      </div>

      <div className="panel">
        <h2>System Checks</h2>
        {loading ? (
          <p className="system-health-loading">Waiting for push data...</p>
        ) : (
          <div className="system-health-checklist">
            {checks.map((check) => (
              <div key={check.label} className="system-health-check-item">
                <span
                  className={`system-health-indicator ${check.ok ? "ok" : "error"}`}
                >
                  {check.ok ? "\u2714" : "\u2716"}
                </span>
                <span className="system-health-check-label">{check.label}</span>
                <span
                  className={`system-health-check-detail ${check.ok ? "" : "error"}`}
                >
                  {check.detail}
                </span>
              </div>
            ))}
          </div>
        )}
      </div>
    </div>
  );
};

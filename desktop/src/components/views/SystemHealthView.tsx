import type React from "react";
import { useMemo } from "react";
import { vrHealthDiagnostics } from "../../core/vrHealthDiagnostics";
import { useVrHealth } from "../../hooks/useVrHealth";
import { useConnectionStore } from "../../stores/connectionStore";
import { useConnectivityStore } from "../../stores/connectivityStore";
import { useFlightStore } from "../../stores/flightStore";

interface CheckItem {
  label: string;
  ok: boolean;
  detail: string;
  advisory?: boolean;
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
  const vrHealth = useVrHealth();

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

    const localAge =
      vrHealth.observedAtMs === null
        ? 0
        : vrHealth.nowMs - vrHealth.observedAtMs;
    for (const diagnostic of vrHealthDiagnostics(vrHealth.status, localAge)) {
      items.push({
        label: diagnostic.label,
        detail: diagnostic.detail,
        ok: diagnostic.state === "pass",
        advisory: diagnostic.state === "advisory",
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
  const requiredChecks = checks.filter((c) => !c.advisory);
  const allOk = requiredChecks.length > 0 && requiredChecks.every((c) => c.ok);
  const failCount = requiredChecks.filter((c) => !c.ok).length;
  const advisoryCount = checks.filter((c) => c.advisory).length;

  return (
    <div className="tab-content system-health-tab">
      <div className="panel">
        <h2>Pre-Flight Checklist</h2>
        <div className="system-health-summary">
          <span
            className={`system-health-badge ${allOk && advisoryCount === 0 ? "ok" : allOk ? "advisory" : "error"}`}
          >
            {loading
              ? "Waiting for data..."
              : allOk
                ? advisoryCount > 0
                  ? "Ready with advisories"
                  : "All Systems Go"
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
                  className={`system-health-indicator ${check.advisory ? "advisory" : check.ok ? "ok" : "error"}`}
                >
                  {check.advisory ? "!" : check.ok ? "\u2714" : "\u2716"}
                </span>
                <span className="system-health-check-label">{check.label}</span>
                <span
                  className={`system-health-check-detail ${check.advisory ? "advisory" : check.ok ? "" : "error"}`}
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

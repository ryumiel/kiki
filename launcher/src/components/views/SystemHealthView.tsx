import React, { useMemo } from "react";
import { useWorldStore } from "../../stores/worldStore";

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
  const coreState = useWorldStore((s) => s.coreState);
  const coreConnected = useWorldStore((s) => s.coreConnected);
  const processStatus = useWorldStore((s) => s.processStatus);
  const pttState = useWorldStore((s) => s.pttState);
  const audioHealth = useWorldStore((s) => s.audioHealth);

  const checks = useMemo<CheckItem[]>(() => {
    const items: CheckItem[] = [];

    // Core API reachable
    items.push({
      label: "Core API",
      ok: coreConnected,
      detail: coreConnected ? "Connected" : "Unreachable",
    });

    // DCS-BIOS connection
    const dcsConnected = coreState?.status?.dcsBios?.connected ?? false;
    items.push({
      label: "DCS-BIOS",
      ok: dcsConnected,
      detail: dcsConnected ? "Connected" : "Disconnected",
    });

    // VAICOM connection
    const vaicomConnected = coreState?.status?.vaicomState?.connected ?? false;
    items.push({
      label: "VAICOM",
      ok: vaicomConnected,
      detail: vaicomConnected ? "Connected" : "Disconnected",
    });

    // Agent service
    const agentConnected = coreState?.status?.agent?.connected ?? false;
    items.push({
      label: "Agent Service",
      ok: agentConnected,
      detail: agentConnected ? "Connected" : "Disconnected",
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
      detail: hasAnyBinding ? "At least one slot bound" : "No PTT bindings configured",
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

    return items;
  }, [coreState, coreConnected, processStatus, pttState, audioHealth]);

  const loading = coreState === null && !coreConnected && audioHealth === null;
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
            {checks.map((check, i) => (
              <div key={`${check.label}-${i}`} className="system-health-check-item">
                <span className={`system-health-indicator ${check.ok ? "ok" : "error"}`}>
                  {check.ok ? "\u2714" : "\u2716"}
                </span>
                <span className="system-health-check-label">{check.label}</span>
                <span className={`system-health-check-detail ${check.ok ? "" : "error"}`}>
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

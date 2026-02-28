import React, { useState, useEffect } from "react";
import * as processApi from "../../core/processApi";
import * as audioApi from "../../core/audioApi";
import * as pttApi from "../../core/pttApi";
import * as coreApi from "../../core/coreApi";
import type { ProcessStatus } from "../../core/processApi";
import type { AudioCaptureStatus } from "../../core/audioApi";
import type { PttState } from "../../core/pttApi";
import type { UnifiedState } from "../../core/coreApi";

interface CheckItem {
  label: string;
  ok: boolean;
  detail: string;
}

/**
 * View D: System Health — pre-flight checklist with red/green indicators,
 * polling process status, audio capture, PTT state, and core connectivity.
 */
export const SystemHealthView: React.FC = () => {
  const [checks, setChecks] = useState<CheckItem[]>([]);
  const [loading, setLoading] = useState(true);
  const [lastRefresh, setLastRefresh] = useState<number>(Date.now());

  useEffect(() => {
    let cancelled = false;

    const refresh = async () => {
      try {
        const [processes, captureStatus, pttState, coreState] = await Promise.all([
          processApi.getProcessStatus().catch((): ProcessStatus[] => []),
          audioApi.getAudioCaptureStatus().catch((): AudioCaptureStatus | null => null),
          pttApi.getPttState().catch((): PttState | null => null),
          coreApi.getState().catch((): UnifiedState | null => null),
        ]);

        if (cancelled) return;

        const items: CheckItem[] = [];

        // Core API reachable
        items.push({
          label: "Core API",
          ok: coreState != null,
          detail: coreState != null ? "Connected" : "Unreachable",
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
        const audioRunning = captureStatus?.is_running ?? false;
        items.push({
          label: "Audio Capture",
          ok: audioRunning,
          detail: audioRunning
            ? `Running — ${captureStatus?.device_name ?? "unknown device"}`
            : "Not running",
        });

        // Audio level — ok if RMS > 0 while capture is active
        const audioHealth = coreState?.audio;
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
        for (const proc of processes) {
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

        setChecks(items);
      } catch (e) {
        console.error("System health check failed:", e);
      } finally {
        if (!cancelled) {
          setLoading(false);
          setLastRefresh(Date.now());
        }
      }
    };

    refresh();
    const interval = setInterval(refresh, 5000);

    return () => {
      cancelled = true;
      clearInterval(interval);
    };
  }, []);

  const allOk = checks.length > 0 && checks.every((c) => c.ok);
  const failCount = checks.filter((c) => !c.ok).length;

  return (
    <div className="tab-content system-health-tab">
      <div className="panel">
        <h2>Pre-Flight Checklist</h2>
        <div className="system-health-summary">
          <span className={`system-health-badge ${allOk ? "ok" : "error"}`}>
            {loading
              ? "Checking..."
              : allOk
                ? "All Systems Go"
                : `${failCount} issue${failCount !== 1 ? "s" : ""} detected`}
          </span>
          <span className="system-health-refresh">
            Last checked: {new Date(lastRefresh).toLocaleTimeString()}
          </span>
        </div>
      </div>

      <div className="panel">
        <h2>System Checks</h2>
        {loading ? (
          <p className="system-health-loading">Running checks...</p>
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

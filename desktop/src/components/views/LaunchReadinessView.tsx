import type React from "react";
import { useCallback, useMemo, useState } from "react";
import { hideWindow } from "../../core/processApi";
import { readinessAudioChecks } from "../../core/readinessAudioChecks";
import { vrHealthDiagnostics } from "../../core/vrHealthDiagnostics";
import { useVrHealth } from "../../hooks/useVrHealth";
import { useConnectionStore } from "../../stores/connectionStore";
import { useConnectivityStore } from "../../stores/connectivityStore";
import { useFlightStore } from "../../stores/flightStore";
import { useUiStore } from "../../stores/uiStore";

interface CheckItem {
  label: string;
  ok: boolean;
  detail: string;
  advisory?: boolean;
  action?: { label: string; onClick: () => void };
  /** Rendered after the detail text (e.g. audio level bar) */
  extra?: React.ReactNode;
}

const RMS_BAR_WIDTH = 80; // px

function AudioLevelBar({ rms }: { rms: number }) {
  const pct = Math.min(100, Math.round(rms * 100));
  const color =
    pct === 0 ? "var(--error)" : pct < 20 ? "var(--warning)" : "var(--success)";
  return (
    <span
      className="launch-readiness-rms-bar-wrap"
      title={`RMS: ${pct}%`}
      role="img"
      aria-label={`Audio level ${pct}%`}
    >
      <span
        className="launch-readiness-rms-bar"
        style={{
          width: `${(pct / 100) * RMS_BAR_WIDTH}px`,
          backgroundColor: color,
        }}
      />
    </span>
  );
}

export const LaunchReadinessView: React.FC = () => {
  const coreConnected = useConnectionStore((s) => s.coreConnected);
  const hydratedOnce = useConnectionStore((s) => s.hydratedOnce);
  const connectivity = useConnectivityStore((s) => s.connectivity);
  const processStatus = useConnectivityStore((s) => s.processStatus);
  const pttState = useFlightStore((s) => s.pttState);
  const audioHealth = useFlightStore((s) => s.audioHealth);
  const { setActiveTab, setSettingsScrollTarget } = useUiStore();

  const vrHealth = useVrHealth();
  const [hiding, setHiding] = useState(false);
  const [hideError, setHideError] = useState<string | null>(null);

  async function goFly() {
    setHiding(true);
    setHideError(null);
    try {
      await hideWindow();
    } catch (error) {
      setHideError(String(error));
    } finally {
      setHiding(false);
    }
  }

  const navigateToSettings = useCallback(
    (section: string) => {
      setSettingsScrollTarget(section);
      setActiveTab("settings");
    },
    [setActiveTab, setSettingsScrollTarget],
  );

  const checks = useMemo<CheckItem[]>(() => {
    const items: CheckItem[] = [];

    // Core API
    items.push({
      label: "Core API",
      ok: coreConnected,
      detail: coreConnected ? "Connected" : "Unreachable",
    });

    // DCS-BIOS
    const dcsConnected = connectivity?.dcs_bios?.connected ?? false;
    items.push({
      label: "DCS-BIOS",
      ok: dcsConnected,
      detail: dcsConnected ? "Connected" : "Disconnected",
      action: {
        label: "Open Telemetry",
        onClick: () => setActiveTab("telemetry"),
      },
    });

    // VAICOM
    const vaicomConnected = connectivity?.vaicom_state?.connected ?? false;
    items.push({
      label: "VAICOM",
      ok: vaicomConnected,
      detail: vaicomConnected ? "Connected" : "Disconnected",
      action: {
        label: "Open Telemetry",
        onClick: () => setActiveTab("telemetry"),
      },
    });

    // Rio
    const rioConnected = connectivity?.rio?.connected ?? false;
    items.push({
      label: "Rio",
      ok: rioConnected,
      detail: rioConnected ? "Connected" : "Disconnected",
    });

    // Audio Capture
    const audioRunning = audioHealth?.is_running ?? false;
    const { level, levelCheck, dropCheck } = readinessAudioChecks(audioHealth);
    items.push({
      label: "Audio Capture",
      ok: audioRunning,
      detail: audioRunning
        ? `Running — ${audioHealth?.device_name ?? "unknown device"}`
        : "Not running",
      action: {
        label: "Open Audio settings",
        onClick: () => navigateToSettings("audio"),
      },
    });
    items.push({
      ...levelCheck,
      extra: level != null ? <AudioLevelBar rms={level} /> : undefined,
    });

    // PTT Bindings
    const hasAnyBinding = pttState
      ? Object.values(pttState.bindings).some((b) => b != null)
      : false;
    items.push({
      label: "PTT Bindings",
      ok: hasAnyBinding,
      detail: hasAnyBinding
        ? "At least one slot bound"
        : "No PTT bindings configured",
      action: {
        label: "Open Push-to-talk settings",
        onClick: () => navigateToSettings("ptt"),
      },
    });
    items.push(dropCheck);

    // Process health
    if (!processStatus.some((proc) => proc.name === "Core")) {
      items.push({
        label: "Core service",
        ok: false,
        advisory: true,
        detail: "Embedded (no process state reported)",
      });
    }
    for (const proc of processStatus) {
      const isRunning = proc.state === "Running";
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
    navigateToSettings,
    setActiveTab,
  ]);

  const loading = !hydratedOnce && !coreConnected;
  const requiredChecks = checks.filter((c) => !c.advisory);
  const allOk = requiredChecks.length > 0 && requiredChecks.every((c) => c.ok);
  const failCount = requiredChecks.filter((c) => !c.ok).length;
  const advisoryCount = checks.filter((c) => c.advisory).length;

  return (
    <div className="launch-readiness-view">
      {/* Summary banner */}
      <div className="launch-readiness-banner">
        <div
          role="status"
          className={`launch-readiness-status ${allOk ? "ok" : loading ? "loading" : "error"}`}
        >
          {loading
            ? "Waiting for the first Core health update…"
            : allOk
              ? advisoryCount > 0
                ? "Ready with advisories"
                : "All Systems Go"
              : `${failCount} issue${failCount !== 1 ? "s" : ""} detected`}
        </div>

        {allOk && (
          <button
            type="button"
            className="launch-readiness-go-fly-btn"
            disabled={hiding}
            onClick={goFly}
          >
            Go Fly — Minimize to Tray
          </button>
        )}
      </div>

      {hideError !== null && (
        <div role="alert">
          Could not minimize to tray. {hideError} Try Go Fly again when ready.
        </div>
      )}

      {coreConnected && !audioHealth?.capture_active && (
        <div className="launch-readiness-mic-test">
          <button
            type="button"
            className="control-btn"
            onClick={() => navigateToSettings("microphone-test")}
          >
            Open microphone test in Settings
          </button>
          <span>Select an input and choose Start microphone test there.</span>
        </div>
      )}

      {!loading && (
        <div className="launch-readiness-checklist">
          {checks.map((check) => {
            const content = (
              <>
                <span
                  className={`launch-readiness-indicator ${check.advisory ? "advisory" : check.ok ? "ok" : "error"}`}
                >
                  {check.advisory ? "!" : check.ok ? "\u2714" : "\u2716"}
                </span>
                <span className="launch-readiness-label">{check.label}</span>
                <span
                  className={`launch-readiness-detail ${check.advisory ? "advisory" : check.ok ? "" : "error"}`}
                >
                  {check.detail}
                </span>
                {check.extra}
              </>
            );

            return check.action ? (
              <button
                type="button"
                key={check.label}
                className="launch-readiness-check-item clickable"
                onClick={check.action.onClick}
              >
                {content}
                <span>{check.action.label}</span>
              </button>
            ) : (
              <div key={check.label} className="launch-readiness-check-item">
                {content}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
};

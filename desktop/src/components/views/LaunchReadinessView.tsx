import type React from "react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import * as audioApi from "../../core/audioApi";
import { getVrHealth, type VrHealthStatus } from "../../core/vrApi";
import { useConnectionStore } from "../../stores/connectionStore";
import { useConnectivityStore } from "../../stores/connectivityStore";
import { useFlightStore } from "../../stores/flightStore";
import { useUiStore } from "../../stores/uiStore";

interface CheckItem {
  label: string;
  ok: boolean;
  detail: string;
  onClick?: () => void;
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

  const [vrHealth, setVrHealth] = useState<VrHealthStatus | null>(null);
  const [micTesting, setMicTesting] = useState(false);
  const micTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    let cancelled = false;
    const poll = async () => {
      try {
        const status = await getVrHealth();
        if (!cancelled) setVrHealth(status);
      } catch {
        // VR health unavailable
      }
    };
    poll();
    const id = setInterval(poll, 2000);
    return () => {
      cancelled = true;
      clearInterval(id);
    };
  }, []);

  // Cleanup mic timer on unmount
  useEffect(() => {
    return () => {
      if (micTimerRef.current) clearTimeout(micTimerRef.current);
    };
  }, []);

  const navigateToSettings = useCallback(
    (section: string) => {
      setSettingsScrollTarget(section);
      setActiveTab("settings");
    },
    [setActiveTab, setSettingsScrollTarget],
  );

  const handleMicTest = async () => {
    if (micTesting) return;
    setMicTesting(true);
    try {
      const wasRunning = audioHealth?.is_running ?? false;
      if (!wasRunning) {
        await audioApi.startAudioCapture(audioHealth?.device_name ?? null);
      }
      micTimerRef.current = setTimeout(async () => {
        if (!wasRunning) {
          try {
            await audioApi.stopAudioCapture();
          } catch {
            /* ignore */
          }
        }
        setMicTesting(false);
      }, 3000);
    } catch {
      setMicTesting(false);
    }
  };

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
      onClick: () => setActiveTab("telemetry"),
    });

    // VAICOM
    const vaicomConnected = connectivity?.vaicom_state?.connected ?? false;
    items.push({
      label: "VAICOM",
      ok: vaicomConnected,
      detail: vaicomConnected ? "Connected" : "Disconnected",
      onClick: () => setActiveTab("telemetry"),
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
    const captureActive = audioHealth?.capture_active ?? false;
    const rms = audioHealth?.rms_level ?? 0;
    items.push({
      label: "Audio Capture",
      ok: audioRunning,
      detail: audioRunning
        ? `Running — ${audioHealth?.device_name ?? "unknown device"}`
        : "Not running",
      onClick: () => navigateToSettings("audio"),
      extra: captureActive ? <AudioLevelBar rms={rms} /> : undefined,
    });

    // Audio Level
    const rmsOk = !captureActive || rms > 0;
    items.push({
      label: "Audio Level",
      ok: rmsOk,
      detail: captureActive
        ? rmsOk
          ? `RMS ${(rms * 100).toFixed(1)}%`
          : "No signal detected"
        : "Capture inactive",
      extra: captureActive ? <AudioLevelBar rms={rms} /> : undefined,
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
      onClick: () => navigateToSettings("ptt"),
    });

    // Audio Drops
    const dropsOk = (audioHealth?.dropped_drain_chunks ?? 0) === 0;
    items.push({
      label: "Audio Drops",
      ok: dropsOk,
      detail: dropsOk
        ? "No drops"
        : `${audioHealth?.dropped_drain_chunks} chunk(s) dropped`,
    });

    // Process health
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

    // VR status
    if (vrHealth !== null) {
      items.push({
        label: "VR Compositor",
        ok: vrHealth.producer_alive,
        detail: vrHealth.producer_alive ? "Active" : "Not active",
      });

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
    navigateToSettings,
    setActiveTab,
  ]);

  const loading = !hydratedOnce && !coreConnected;
  const allOk = checks.length > 0 && checks.every((c) => c.ok);
  const failCount = checks.filter((c) => !c.ok).length;

  return (
    <div className="launch-readiness-view">
      {/* Summary banner */}
      <div className="launch-readiness-banner">
        <div
          className={`launch-readiness-status ${allOk ? "ok" : loading ? "loading" : "error"}`}
        >
          {loading
            ? "Waiting for data..."
            : allOk
              ? "All Systems Go"
              : `${failCount} issue${failCount !== 1 ? "s" : ""} detected`}
        </div>

        {allOk && (
          <button
            type="button"
            className="launch-readiness-go-fly-btn"
            onClick={async () => {
              try {
                const { getCurrentWindow } = await import(
                  "@tauri-apps/api/window"
                );
                await getCurrentWindow().hide();
              } catch {
                // Fallback: minimize
                try {
                  const { getCurrentWindow } = await import(
                    "@tauri-apps/api/window"
                  );
                  await getCurrentWindow().minimize();
                } catch {
                  /* ignore */
                }
              }
            }}
          >
            Go Fly — Minimize to Tray
          </button>
        )}
      </div>

      {/* Mic test */}
      <div className="launch-readiness-mic-test">
        <button
          type="button"
          className={`control-btn${micTesting ? " stop" : " start"}`}
          onClick={handleMicTest}
          disabled={micTesting}
        >
          {micTesting ? "Recording... (3s)" : "Test Mic"}
        </button>
        {micTesting && (
          <span className="launch-readiness-mic-indicator">
            Listening for audio signal...
          </span>
        )}
      </div>

      {/* Checklist */}
      <div className="launch-readiness-checklist">
        {loading ? (
          <p className="system-health-loading">Waiting for push data...</p>
        ) : (
          checks.map((check) => {
            const content = (
              <>
                <span
                  className={`launch-readiness-indicator ${check.ok ? "ok" : "error"}`}
                >
                  {check.ok ? "\u2714" : "\u2716"}
                </span>
                <span className="launch-readiness-label">{check.label}</span>
                <span
                  className={`launch-readiness-detail ${check.ok ? "" : "error"}`}
                >
                  {check.detail}
                </span>
                {check.extra}
              </>
            );

            return check.onClick ? (
              <button
                type="button"
                key={check.label}
                className="launch-readiness-check-item clickable"
                onClick={check.onClick}
                title="Click to navigate to settings"
              >
                {content}
              </button>
            ) : (
              <div key={check.label} className="launch-readiness-check-item">
                {content}
              </div>
            );
          })
        )}
      </div>
    </div>
  );
};

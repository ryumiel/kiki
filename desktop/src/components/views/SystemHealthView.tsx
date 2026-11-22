import type React from "react";
import { useMemo } from "react";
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
}

export const SystemHealthView: React.FC = () => {
  const coreConnected = useConnectionStore((s) => s.coreConnected);
  const hydratedOnce = useConnectionStore((s) => s.hydratedOnce);
  const connectivity = useConnectivityStore((s) => s.connectivity);
  const processStatus = useConnectivityStore((s) => s.processStatus);
  const pttState = useFlightStore((s) => s.pttState);
  const audioHealth = useFlightStore((s) => s.audioHealth);
  const setActiveTab = useUiStore((s) => s.setActiveTab);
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
      label: "Rio connection",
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
    const rms = audioHealth?.rms_level;
    const rmsOk = rms != null && rms > 0;
    items.push({
      label: "Audio Level",
      ok: captureActive && rmsOk,
      advisory: !captureActive || rms == null,
      detail: captureActive
        ? rms == null
          ? "Waiting for input level"
          : rmsOk
            ? `RMS ${((audioHealth?.rms_level ?? 0) * 100).toFixed(1)}%`
            : "No signal detected"
        : "Not checked",
    });

    // Audio drops — ok if no drain chunks dropped
    const drops = audioHealth?.dropped_drain_chunks;
    const dropsOk = drops === 0;
    items.push({
      label: "Audio Drops",
      ok: dropsOk,
      advisory: drops == null,
      detail:
        drops == null
          ? "Unavailable"
          : dropsOk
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
      const isRunning = proc.state === "Running";
      const hasFailed =
        typeof proc.state === "object" && "Failed" in proc.state;
      items.push({
        label: `${proc.name} service`,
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
  const failures = checks.filter((check) => !check.ok && !check.advisory);
  const advisories = checks.filter((check) => check.advisory);
  const passing = checks.filter((check) => check.ok && !check.advisory);

  function rows(items: CheckItem[]) {
    return (
      <dl className="system-health-list">
        {items.map((check) => (
          <div key={check.label} className="system-health-check-item">
            <dt>
              <span
                aria-hidden="true"
                className={`system-health-indicator ${check.advisory ? "advisory" : check.ok ? "ok" : "error"}`}
              >
                {check.advisory ? "!" : check.ok ? "✔" : "✖"}
              </span>
              <span>{check.label}</span>
            </dt>
            <dd>{check.detail}</dd>
          </div>
        ))}
      </dl>
    );
  }

  return (
    <section className="tab-content panel system-health-tab">
      <h2>System Health</h2>
      {loading ? (
        <p role="status">Waiting for the first Core health update…</p>
      ) : (
        <>
          <h3>
            {failures.length
              ? `Needs attention (${failures.length})`
              : "No failed checks"}
          </h3>
          {failures.length > 0 && rows(failures)}
          {failures.some(
            (check) =>
              check.label === "Rio connection" || check.label === "Rio service",
          ) && (
            <button
              type="button"
              className="control-btn"
              onClick={() => setActiveTab("dashboard")}
            >
              Open Rio service controls
            </button>
          )}
          {advisories.length > 0 && (
            <details className="system-health-group">
              <summary>Advisories ({advisories.length})</summary>
              {rows(advisories)}
            </details>
          )}
          {passing.length > 0 && (
            <details className="system-health-group">
              <summary>Passing checks ({passing.length})</summary>
              {rows(passing)}
            </details>
          )}
        </>
      )}
    </section>
  );
};

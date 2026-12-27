import type React from "react";
import { useMemo } from "react";
import { readinessAudioChecks } from "../../core/readinessAudioChecks";
import { useVrHealth } from "../../hooks/useVrHealth";
import { useConnectionStore } from "../../stores/connectionStore";
import { useConnectivityStore } from "../../stores/connectivityStore";
import { useFlightStore } from "../../stores/flightStore";
import { useUiStore } from "../../stores/uiStore";
import { type HealthCheck, processChecks, vrChecks } from "./healthChecks";

export const SystemHealthView: React.FC = () => {
  const coreConnected = useConnectionStore((s) => s.coreConnected);
  const hydratedOnce = useConnectionStore((s) => s.hydratedOnce);
  const connectivity = useConnectivityStore((s) => s.connectivity);
  const processStatus = useConnectivityStore((s) => s.processStatus);
  const pttState = useFlightStore((s) => s.pttState);
  const audioHealth = useFlightStore((s) => s.audioHealth);
  const setActiveTab = useUiStore((s) => s.setActiveTab);
  const vrHealth = useVrHealth();

  const checks = useMemo<HealthCheck[]>(() => {
    const items: HealthCheck[] = [];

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

    const { levelCheck, dropCheck } = readinessAudioChecks(audioHealth);
    items.push(levelCheck, dropCheck);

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

    items.push(
      ...processChecks(processStatus, (name) => `${name} service`),
      ...vrChecks(vrHealth),
    );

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

  function rows(items: HealthCheck[]) {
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

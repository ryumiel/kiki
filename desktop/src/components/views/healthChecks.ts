import type { ProcessStatus } from "../../core/processApi";
import { vrHealthDiagnostics } from "../../core/vrHealthDiagnostics";
import type { TimedVrHealth } from "../../hooks/useVrHealth";

export interface HealthCheck {
  label: string;
  ok: boolean;
  detail: string;
  advisory?: boolean;
}

export function processChecks(
  processes: readonly ProcessStatus[],
  processLabel: (name: string) => string,
): HealthCheck[] {
  const checks: HealthCheck[] = [];
  if (!processes.some((proc) => proc.name === "Core")) {
    checks.push({
      label: "Core service",
      ok: false,
      advisory: true,
      detail: "Embedded (no process state reported)",
    });
  }
  for (const { name, state } of processes) {
    const isRunning = state === "Running";
    checks.push({
      label: processLabel(name),
      ok: isRunning,
      detail:
        typeof state === "string"
          ? state
          : typeof state === "object" && state !== null && "Failed" in state
            ? `Failed: ${state.Failed}`
            : "Unknown",
    });
  }
  return checks;
}

export function vrChecks({
  status,
  observedAtMs,
  nowMs,
}: TimedVrHealth): HealthCheck[] {
  const localAge = observedAtMs === null ? 0 : nowMs - observedAtMs;
  return vrHealthDiagnostics(status, localAge).map(
    ({ label, detail, state }) => ({
      label,
      detail,
      ok: state === "pass",
      advisory: state === "advisory",
    }),
  );
}

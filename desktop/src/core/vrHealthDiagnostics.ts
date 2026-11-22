import type { VrHealthStatus } from "./vrApi";

export type VrDiagnosticState = "pass" | "advisory";

export interface VrDiagnostic {
  label: string;
  detail: string;
  state: VrDiagnosticState;
}

const FRESHNESS_MS = 5_000;

function formatAge(ms: number): string {
  if (ms < 1_000) return `${Math.floor(ms)} ms`;
  if (ms < 60_000) return `${Math.floor(ms / 1_000)} s`;
  return `${Math.floor(ms / 60_000)} min`;
}

function ageDetail(prefix: string, ageMs: number | null): string {
  return ageMs === null
    ? `${prefix}: never observed`
    : `${prefix}: ${formatAge(ageMs)} ago (historical)`;
}

/**
 * Interprets transport-aged VR observations for both desktop health views.
 * These rows are advisory because protocol v4 has no consumer liveness proof.
 */
export function vrHealthDiagnostics(
  status: VrHealthStatus | null,
  localAgeMs: number,
): VrDiagnostic[] {
  if (status === null) {
    return [
      {
        label: "VR Worker Observation",
        detail: "Unavailable",
        state: "advisory",
      },
      {
        label: "VR Payload Receipt",
        detail: "Payload receipt: never observed",
        state: "advisory",
      },
      {
        label: "VR Publication",
        detail: "Publication: never observed",
        state: "advisory",
      },
      {
        label: "VR Consumer Observation",
        detail: "Unknown in Protocol v4",
        state: "advisory",
      },
    ];
  }

  const snapshotAge =
    status.snapshot_age_ms === null
      ? null
      : status.snapshot_age_ms + Math.max(0, localAgeMs);
  const workerFresh =
    status.producer_available &&
    status.producer_alive &&
    snapshotAge !== null &&
    snapshotAge < FRESHNESS_MS;
  const workerDetail = !status.producer_available
    ? "Unavailable"
    : workerFresh
      ? `Recent worker observation: ${formatAge(snapshotAge)} ago`
      : snapshotAge === null
        ? "Worker observation: never observed"
        : `Worker observation stale: ${formatAge(snapshotAge)} ago`;

  return [
    {
      label: "VR Worker Observation",
      detail: workerDetail,
      state: workerFresh ? "pass" : "advisory",
    },
    {
      label: "VR Payload Receipt",
      detail: ageDetail(
        "Payload receipt",
        status.last_payload_age_ms === null
          ? null
          : status.last_payload_age_ms + Math.max(0, localAgeMs),
      ),
      state: "advisory",
    },
    {
      label: "VR Publication",
      detail: ageDetail(
        "Publication",
        status.last_publication_age_ms === null
          ? null
          : status.last_publication_age_ms + Math.max(0, localAgeMs),
      ),
      state: "advisory",
    },
    {
      label: "VR Consumer Observation",
      detail: status.consumer_liveness_known
        ? status.consumer_alive
          ? "Consumer reported alive"
          : "Consumer reported unavailable"
        : "Unknown in Protocol v4",
      state:
        status.consumer_liveness_known && status.consumer_alive
          ? "pass"
          : "advisory",
    },
  ];
}

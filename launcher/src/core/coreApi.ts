import { invoke } from "@tauri-apps/api/core";

interface HealthResponse {
  status: string;
  version: string;
}

interface SourceStatus {
  connected: boolean;
  stale: boolean;
  epoch: number;
}

export interface UnifiedState {
  version: string;
  revision: number;
  status: {
    dcsBios: SourceStatus;
    vaicomState: SourceStatus;
    vaicomEvents: SourceStatus;
    dcsLua: SourceStatus;
    agent: SourceStatus;
  };
  snapshot: {
    kinematics: Record<string, number | null>;
    phase: string;
    phase_confidence: number;
  };
  comms?: {
    mission: unknown;
    player: unknown;
    radios: Array<{ name: string; frequency_mhz: number; modulation?: string; volume?: number; guard?: boolean }>;
    recipients: unknown;
  };
  engine: unknown;
  fuel: unknown;
  controls: unknown;
  systems: unknown;
  warnings: unknown;
  armament: unknown;
  identity: unknown;
  power_state: unknown;
}

export async function getHealth(): Promise<HealthResponse> {
  return invoke<HealthResponse>("get_core_health");
}

export async function getState(): Promise<UnifiedState> {
  return invoke<UnifiedState>("get_core_state");
}

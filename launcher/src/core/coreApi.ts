import { invoke } from "@tauri-apps/api/core";

interface HealthResponse {
  status: string;
  version: string;
}

interface ContextSnapshot {
  dcs: {
    connected: boolean;
  };
  vaicom: {
    enabled: boolean;
    connected: boolean;
  };
}

export async function getHealth(): Promise<HealthResponse> {
  return invoke<HealthResponse>("get_core_health");
}

export async function getState(): Promise<ContextSnapshot> {
  return invoke<ContextSnapshot>("get_core_state");
}

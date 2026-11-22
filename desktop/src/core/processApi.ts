import { invokeCommand as invoke } from "./invoke";

// ── Types ──────────────────────────────────────────────────────────────────

export interface ProcessStatus {
  name: string;
  state: "Stopped" | "Starting" | "Running" | "Stopping" | { Failed: string };
  pid: number | null;
  uptime_seconds: number | null;
  rio_voice?: RioVoiceStatus;
}

export type RioProvider = "grok" | "openai";

export interface RioPreferences {
  provider: RioProvider;
  openai_auth_path: string | null;
}

export interface RioVoiceStatus {
  launch: string;
  provider: RioProvider;
  state:
    | "starting"
    | "waiting_for_audio"
    | "ready"
    | "openai_auth_required"
    | "grok_key_required"
    | "provider_unavailable"
    | "process_exited";
}

// ── Commands ───────────────────────────────────────────────────────────────

export async function getProcessStatus(): Promise<ProcessStatus[]> {
  return invoke<ProcessStatus[]>("get_process_status");
}

export async function startRio(): Promise<void> {
  await invoke("start_rio");
}

export async function stopRio(): Promise<void> {
  await invoke("stop_rio");
}

export async function restartRio(): Promise<void> {
  await invoke("restart_rio");
}

export async function getRioPreferences(): Promise<RioPreferences | null> {
  return invoke<RioPreferences | null>("get_rio_preferences");
}

export async function applyRioPreferences(
  preferences: RioPreferences,
): Promise<RioPreferences> {
  return invoke<RioPreferences>("apply_rio_preferences", { preferences });
}

export async function getAppMode(): Promise<string> {
  return invoke<string>("get_app_mode");
}

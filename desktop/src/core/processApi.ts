export { isAbsolute as isAbsoluteRioPath } from "@tauri-apps/api/path";

import type { RioPreferences } from "../contracts/RioPreferences";
import type { RioProvider } from "../contracts/RioProvider";
import type { RioVoiceStatus } from "../contracts/RioVoiceStatus";
import { invokeCommand as invoke } from "./invoke";

export type { RioPreferences, RioProvider, RioVoiceStatus };

// ── Types ──────────────────────────────────────────────────────────────────

export interface ProcessStatus {
  name: string;
  state: "Stopped" | "Starting" | "Running" | "Stopping" | { Failed: string };
  pid: number | null;
  uptime_seconds: number | null;
  rio_voice?: RioVoiceStatus;
}

// ── Commands ───────────────────────────────────────────────────────────────

export async function hideWindow(): Promise<void> {
  await invoke("hide_window");
}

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
  restartIfRunning = false,
): Promise<RioPreferences> {
  return invoke<RioPreferences>("apply_rio_preferences", {
    preferences,
    restartIfRunning,
  });
}

export async function getAppMode(): Promise<string> {
  return invoke<string>("get_app_mode");
}

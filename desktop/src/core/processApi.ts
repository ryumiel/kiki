import { invokeCommand as invoke } from "./invoke";

// ── Types ──────────────────────────────────────────────────────────────────

export interface ProcessStatus {
  name: string;
  state: "Stopped" | "Starting" | "Running" | "Stopping" | { Failed: string };
  pid: number | null;
  uptime_seconds: number | null;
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

export async function getAppMode(): Promise<string> {
  return invoke<string>("get_app_mode");
}

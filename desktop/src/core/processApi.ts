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

export async function startAgent(): Promise<void> {
  await invoke("start_agent");
}

export async function stopAgent(): Promise<void> {
  await invoke("stop_agent");
}

export async function restartAgent(): Promise<void> {
  await invoke("restart_agent");
}

export async function getAppMode(): Promise<string> {
  return invoke<string>("get_app_mode");
}

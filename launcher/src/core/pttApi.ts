import { invoke } from "@tauri-apps/api/core";

// ── Types ──────────────────────────────────────────────────────────────────

export type PttTxSlot = "TX1" | "TX2" | "TX3" | "TX4";

export interface JoystickButton {
  device_uuid: string | null;
  device_name: string;
  button_code: number;
}

export interface PttBinding {
  button: JoystickButton;
  display_name: string;
}

export interface PttState {
  active_channel: PttTxSlot | null;
  bindings: Record<PttTxSlot, PttBinding>;
  is_listening: boolean;
  listening_channel: PttTxSlot | null;
}

export interface CapturedBinding {
  channel: PttTxSlot;
  binding: PttBinding;
}

export interface SlotRecipient {
  callsign: string;
  category: string;
}

export interface PttSlotInfo {
  slot: PttTxSlot;
  label: string;
  radio_name: string | null;
  frequency_mhz: number | null;
  recipients: SlotRecipient[];
}

// ── Commands ───────────────────────────────────────────────────────────────

export async function getPttState(): Promise<PttState> {
  return invoke<PttState>("get_ptt_state");
}

export async function getPttSlotInfo(): Promise<PttSlotInfo[]> {
  return invoke<PttSlotInfo[]>("get_ptt_slot_info");
}

export async function setPttBinding(channel: PttTxSlot, binding: PttBinding | null): Promise<void> {
  await invoke("set_ptt_binding", { channel, binding });
}

export async function startPttListening(channel: PttTxSlot): Promise<void> {
  await invoke("start_ptt_listening", { channel });
}

export async function pollCapturedBinding(): Promise<CapturedBinding | null> {
  return invoke<CapturedBinding | null>("poll_captured_binding");
}

export async function simulatePtt(channel: PttTxSlot, pressed: boolean): Promise<void> {
  await invoke("simulate_ptt", { channel, pressed });
}

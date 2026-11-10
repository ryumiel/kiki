import type { ConfigurationCommit } from "../contracts/ConfigurationCommit";
import { invokeCommand as invoke } from "./invoke";
import { requireConfigurationCommit } from "./settingsHost";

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

export interface AircraftSummary {
  id: string;
  display_name: string;
}

export interface AircraftTxSlotDef {
  slot: PttTxSlot;
  label: string;
}

export interface PttSmokeResult {
  channel: PttTxSlot;
  hold_ms: number;
  elapsed_ms: number;
  session_active_after_release: boolean;
}

// ── Commands ───────────────────────────────────────────────────────────────

export async function getAvailableAircraft(): Promise<AircraftSummary[]> {
  return invoke<AircraftSummary[]>("get_available_aircraft");
}

export async function getAircraftTxSlots(
  aircraftId: string,
): Promise<AircraftTxSlotDef[]> {
  return invoke<AircraftTxSlotDef[]>("get_aircraft_tx_slots", { aircraftId });
}

export async function getAircraftPttBindings(
  aircraftId: string,
): Promise<Record<string, PttBinding>> {
  return invoke<Record<string, PttBinding>>("get_aircraft_ptt_bindings", {
    aircraftId,
  });
}

export async function getPttState(): Promise<PttState> {
  return invoke<PttState>("get_ptt_state");
}

export async function getPttSlotInfo(): Promise<PttSlotInfo[]> {
  return invoke<PttSlotInfo[]>("get_ptt_slot_info");
}

export async function setPttBinding(
  channel: PttTxSlot,
  binding: PttBinding | null,
  aircraftId?: string,
): Promise<void> {
  requireConfigurationCommit(
    await invoke<ConfigurationCommit>("set_ptt_binding", {
      channel,
      binding,
      aircraftId: aircraftId ?? null,
    }),
  );
}

export async function startPttListening(channel: PttTxSlot): Promise<void> {
  await invoke("start_ptt_listening", { channel });
}

export async function pollCapturedBinding(): Promise<CapturedBinding | null> {
  return invoke<CapturedBinding | null>("poll_captured_binding");
}

export async function stopPttListening(): Promise<void> {
  await invoke("stop_ptt_listening");
}

export async function simulatePtt(
  channel: PttTxSlot,
  pressed: boolean,
): Promise<void> {
  await invoke("simulate_ptt", { channel, pressed });
}

export async function runPttSmoke(
  channel: PttTxSlot,
  holdMs?: number,
): Promise<PttSmokeResult> {
  const args: { channel: PttTxSlot; holdMs?: number } = { channel };
  if (holdMs !== undefined) {
    args.holdMs = holdMs;
  }
  return invoke<PttSmokeResult>("run_ptt_smoke", args);
}

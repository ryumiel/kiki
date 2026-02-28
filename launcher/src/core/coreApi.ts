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

export interface MissionContext {
  theatre?: string | null;
  title?: string | null;
  briefing?: string | null;
  details?: string | null;
  multiplayer?: boolean | null;
}

export interface PlayerInfo {
  callsign?: string | null;
  username?: string | null;
  coalition?: string | null;
  unit_id?: number | null;
  airborne?: boolean | null;
}

export interface RecipientInfo {
  id_: number;
  callsign: string;
  fullname?: string | null;
  type?: string | null;
  freq?: number | null;
  coalition?: string | null;
  ishuman?: boolean | null;
  mod?: string | null;
  index?: number | null;
  range?: number | null;
  pos?: unknown;
  altfreq?: number[] | null;
  playerid?: string | null;
}

export interface CommsRadio {
  name: string;
  frequency_mhz: number;
  modulation?: string | null;
  volume?: number | null;
  guard?: boolean | null;
}

export interface CommsState {
  mission: MissionContext;
  player: PlayerInfo;
  radios: CommsRadio[];
  recipients: Record<string, Record<string, RecipientInfo>>;
  presets?: unknown;
  transcripts?: unknown;
}

export interface AudioHealthSnapshot {
  capture_active: boolean;
  device_name?: string | null;
  rms_level: number;
  ptt_active: boolean;
  dropped_spsc_samples: number;
  dropped_drain_chunks: number;
  dropped_drain_chunks_16k: number;
  error_flag: boolean;
  last_error?: string | null;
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
  comms?: CommsState;
  audio?: AudioHealthSnapshot;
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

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
  agent?: {
    connected: boolean;
  };
  snapshot?: {
    kinematics?: {
      ias_kts?: number | null;
      altitude_ft?: number | null;
      vs_fpm?: number | null;
      aoa_deg?: number | null;
      mach_number?: number | null;
      tas_ms?: number | null;
      g_force?: number | null;
      heading_rad?: number | null;
      pitch_rad?: number | null;
      bank_rad?: number | null;
      slip_ball?: number | null;
      radar_alt_ft?: number | null;
    };
    phase?: string | null;
    phase_confidence?: number | null;
  };
  engine?: {
    left?: {
      rpm_pct?: number | null;
      tit_c?: number | null;
      ff_kgs?: number | null;
      rpm_indicated?: number | null;
      tit_indicated?: number | null;
      nozzle_pos?: number | null;
      afterburner_zone?: number | null;
      afterburner_l?: boolean | null;
    };
    right?: {
      rpm_pct?: number | null;
      tit_c?: number | null;
      ff_kgs?: number | null;
      rpm_indicated?: number | null;
      tit_indicated?: number | null;
      nozzle_pos?: number | null;
      afterburner_zone?: number | null;
      afterburner_r?: boolean | null;
    };
  };
  fuel?: {
    total_lbs?: number | null;
    internal_kg?: number | null;
    external_kg?: number | null;
    bingo_lbs?: number | null;
    warn_bingo?: boolean | null;
    warn_fuel_low_l?: boolean | null;
    warn_fuel_low_r?: boolean | null;
  };
  controls?: {
    gear?: {
      lever_down?: boolean | null;
      nose_down?: boolean | null;
      left_down?: boolean | null;
      right_down?: boolean | null;
    } | null;
    flaps_normalized?: number | null;
    hook_down?: boolean | null;
    speedbrake_normalized?: number | null;
    spoiler_il?: number | null;
    spoiler_ir?: number | null;
    wing_sweep_emergency?: number | null;
    weight_on_wheels?: boolean | null;
  };
  systems?: {
    hyd_press_comb?: number | null;
    hyd_press_fly?: number | null;
    gen_l_sw?: boolean | null;
    gen_r_sw?: boolean | null;
    emerg_gen_sw?: boolean | null;
    afcs_pitch?: boolean | null;
    afcs_roll?: boolean | null;
    master_caution?: boolean | null;
    master_arm?: boolean | null;
    gun_rate_high?: boolean | null;
    gun_rate_low?: boolean | null;
  };
  warnings?: {
    warnings?: Record<string, boolean>;
  };
  armament?: {
    weapon_stations?: Array<{
      index: number;
      count: number;
      weapon_name?: string | null;
    }>;
    cannon_shells?: number | null;
  };
  identity?: {
    aircraft_type?: string | null;
    pilot_name?: string | null;
    mission_start_s?: number | null;
  };
  power_state?: string | null;
}

export async function getHealth(): Promise<HealthResponse> {
  return invoke<HealthResponse>("get_core_health");
}

export async function getState(): Promise<ContextSnapshot> {
  return invoke<ContextSnapshot>("get_core_state");
}

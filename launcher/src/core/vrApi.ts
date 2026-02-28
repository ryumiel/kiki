import { invoke } from "@tauri-apps/api/core";

// ── Types ──────────────────────────────────────────────────────────────────

export interface ZoneConfig {
  enabled: boolean;
  anchor: string;
  max_stack: number;
  dismiss_ms: number;
  width_m: number;
  depth_m: number;
  slice_count: number;
}

export interface StyleOverridesConfig {
  subtitle_font_size: number | null;
  comms_font_size: number | null;
  checklist_font_size: number | null;
  padding_px: number | null;
  bg_color: string | null;
  text_color: string | null;
  border_color: string | null;
  opacity: number | null;
}

export interface VrSettings {
  safe_zone_deg: number;
  cylinder_radius_m: number;
  cylinder_vertical_offset_m: number;
  theme_preset: string;
  style_overrides: StyleOverridesConfig;
  subtitle: ZoneConfig;
  comms_card: ZoneConfig;
  checklist: ZoneConfig;
}

// ── Commands ───────────────────────────────────────────────────────────────

export async function updateVrPreview(settings: VrSettings): Promise<void> {
  await invoke("update_vr_preview", { settings });
}

export async function launchPreview(): Promise<void> {
  await invoke("launch_preview");
}

export async function stopPreview(): Promise<void> {
  await invoke("stop_preview");
}

export async function launchPreviewConfig(): Promise<void> {
  await invoke("launch_preview_config");
}

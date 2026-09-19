import { invokeCommand as invoke } from "./invoke";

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

export interface EarconConfig {
  enabled: boolean;
  volume: number;
}

export interface AccessibilityConfig {
  /** Enable shape coding: prepend a shape indicator before severity-coloured text. */
  shape_coding: boolean;
  /**
   * Font size preset: "glance" (~24 arcmin), "readable" (~18 arcmin),
   * "fine" (~12 arcmin), or "custom".
   */
  font_size_preset: string;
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
  /** Flight phases during which non-warning overlays are suppressed (DND mode). */
  dnd_phases: string[];
  /** Audio earcon configuration for overlay event feedback. */
  earcons: EarconConfig;
  /** Accessibility settings: shape coding and angular font sizing. */
  accessibility: AccessibilityConfig;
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

// ── Profile types ───────────────────────────────────────────────────────────

export type ProfileId = "minimal" | "standard" | "full_hud" | "custom";

export interface ProfileInfo {
  id: ProfileId;
  label: string;
}

export interface ActiveProfile {
  id: ProfileId;
  label: string;
}

// ── Profile commands ────────────────────────────────────────────────────────

export async function listVrProfiles(): Promise<ProfileInfo[]> {
  return await invoke("list_vr_profiles");
}

export async function getActiveVrProfile(
  settings: VrSettings,
): Promise<ActiveProfile> {
  return await invoke("get_active_vr_profile", { settings });
}

export async function applyVrProfile(
  profileId: ProfileId,
  settings: VrSettings,
): Promise<VrSettings> {
  return await invoke("apply_vr_profile", { profileId, settings });
}

// ── Health ──────────────────────────────────────────────────────────────────

export interface VrHealthStatus {
  /** A bridge was available during the most recently completed worker tick. */
  producer_available: boolean;
  /** A bridge tick observed less than five seconds ago. */
  producer_alive: boolean;
  /** Age of the worker observation when the backend answered, or never. */
  snapshot_age_ms: number | null;
  /** Age of the last payload that reached the bridge, or never. */
  last_payload_age_ms: number | null;
  /** Age of the last coherent frame publication, or never. */
  last_publication_age_ms: number | null;
  consumer_liveness_known: boolean;
  consumer_alive: boolean;
}

export async function getVrHealth(): Promise<VrHealthStatus> {
  return await invoke("get_vr_health");
}

import { invokeCommand as invoke } from "./invoke";

// ── Types ──────────────────────────────────────────────────────────────────

export interface ConfigKeyInfo {
  key: string;
  value_type: string;
  file: string;
  secret: boolean;
  description: string;
  current_value: string | null;
  default_value: string | null;
}

export interface DcsPathsResult {
  install_path: string | null;
  saved_games_path: string | null;
}

// ── Commands ───────────────────────────────────────────────────────────────

export async function getSettings<T = unknown>(): Promise<T> {
  return invoke<T>("get_settings");
}

export async function saveSettings(settings: unknown): Promise<void> {
  await invoke("save_settings", { settings });
}

export async function getAllConfigKeys(): Promise<ConfigKeyInfo[]> {
  return invoke<ConfigKeyInfo[]>("get_all_config_keys");
}

export async function setEnvValue(key: string, value: string): Promise<void> {
  await invoke("set_env_value", { key, value });
}

export async function detectDcsPaths(): Promise<DcsPathsResult> {
  return invoke<DcsPathsResult>("detect_dcs_paths");
}

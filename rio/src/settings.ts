import * as fs from "node:fs";
import * as path from "node:path";
import { createLogger } from "./logging";
import type { AppPaths } from "./paths";

const log = createLogger("rio:settings");

export type SettingsJson = {
  xai?: {
    voice?: string | null;
    model?: string | null;
    reasoning_effort?: "high" | "none" | null;
    [k: string]: unknown;
  };
  [k: string]: unknown;
};

export type XaiSettingsFromFile = {
  voice?: string;
  model?: string;
  reasoningEffort?: "high" | "none";
};

export function loadSettingsJson(paths: AppPaths): SettingsJson | null {
  const settingsPath = path.join(paths.config, "settings.json");
  if (!fs.existsSync(settingsPath)) {
    return null;
  }

  try {
    const raw = fs.readFileSync(settingsPath, "utf8");
    return JSON.parse(raw) as SettingsJson;
  } catch (err) {
    log.warn(
      { err: err instanceof Error ? err : new Error(String(err)) },
      "Failed to read settings.json; ignoring",
    );
    return null;
  }
}

export function loadXaiSettingsFromSettingsJson(
  paths: AppPaths,
): XaiSettingsFromFile {
  const settings = loadSettingsJson(paths);
  const xai = settings?.xai;

  const voice = typeof xai?.voice === "string" ? xai.voice.trim() : undefined;
  const model = typeof xai?.model === "string" ? xai.model.trim() : undefined;

  const reasoning = xai?.reasoning_effort;
  if (reasoning != null && reasoning !== "high" && reasoning !== "none")
    throw new Error("Invalid xai.reasoning_effort: expected high or none");
  return {
    reasoningEffort: reasoning ?? undefined,
    voice: voice && voice.length > 0 ? voice : undefined,
    model: model && model.length > 0 ? model : undefined,
  };
}

import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import * as dotenv from "dotenv";
import { createLogger } from "./logging";

const log = createLogger("rio:paths");

export interface AppPaths {
  root: string;
  config: string;
  logs: string;
  dcsBackups: string;
  runtime: string;
  mode: "dev" | "installed" | "custom";
}

export function resolveAppPaths(): AppPaths {
  const customRoot = process.env.KIKI_DATA_DIR?.trim();
  if (customRoot) {
    return fromRoot(customRoot, "custom");
  }

  if (process.env.KIKI_DEV === "1") {
    const repoRoot = findRepoRoot(__dirname);
    if (repoRoot) {
      const devRoot = path.join(repoRoot, ".kiki-dev");
      return fromRoot(devRoot, "dev");
    }
  }

  const installedRoot = getInstalledRoot();
  return fromRoot(installedRoot, "installed");
}

export function ensureDirs(paths: AppPaths): void {
  fs.mkdirSync(paths.root, { recursive: true });
  fs.mkdirSync(paths.config, { recursive: true });
  fs.mkdirSync(paths.logs, { recursive: true });
  fs.mkdirSync(paths.dcsBackups, { recursive: true });
  fs.mkdirSync(paths.runtime, { recursive: true });
}

/**
 * Loads ONLY XAI_API_KEY from the app-data `.env` file, and only if it's not
 * already provided via the process environment (e.g. injected by the launcher).
 *
 * Rationale: model/voice come from settings.json; we avoid implicitly loading
 * unrelated env vars from disk.
 */
export function loadApiKeyFromEnvFile(paths: AppPaths): void {
  const existing = process.env.XAI_API_KEY;
  if (existing && existing.trim().length > 0) {
    return;
  }

  const envPath = path.join(paths.config, ".env");
  if (!fs.existsSync(envPath)) {
    return;
  }

  try {
    const raw = fs.readFileSync(envPath, "utf8");
    const parsed = dotenv.parse(raw);
    const apiKey = parsed.XAI_API_KEY;
    if (apiKey && apiKey.trim().length > 0) {
      process.env.XAI_API_KEY = apiKey;
    }
  } catch (err) {
    log.warn(
      { err: err instanceof Error ? err : new Error(String(err)) },
      "Failed to parse .env for XAI_API_KEY; ignoring",
    );
  }
}

function fromRoot(
  root: string,
  mode: "dev" | "installed" | "custom",
): AppPaths {
  return {
    root,
    config: path.join(root, "config"),
    logs: path.join(root, "logs"),
    dcsBackups: path.join(root, "dcs-backups"),
    runtime: path.join(root, "runtime"),
    mode,
  };
}

function findRepoRoot(startDir: string): string | null {
  let current = startDir;

  while (true) {
    const packageJsonPath = path.join(current, "package.json");
    if (fs.existsSync(packageJsonPath)) {
      return current;
    }

    const parent = path.dirname(current);
    if (parent === current) {
      return null;
    }
    current = parent;
  }
}

function getInstalledRoot(): string {
  if (process.platform === "win32") {
    const appData = process.env.APPDATA || ".";
    return path.join(appData, "Kiki");
  }

  const xdgDataHome = process.env.XDG_DATA_HOME?.trim();
  if (xdgDataHome) {
    return path.join(xdgDataHome, "kiki");
  }

  const home = process.env.HOME || os.homedir();
  return path.join(home, ".local", "share", "kiki");
}

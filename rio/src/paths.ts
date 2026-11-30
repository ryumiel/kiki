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
  const customRoot = process.env.KIKI_DATA_DIR;
  if (customRoot?.trim()) {
    const components =
      process.platform === "win32"
        ? customRoot.split(/[\\/]/)
        : customRoot.split("/");
    if (!path.isAbsolute(customRoot) || components.includes("..")) {
      throw new Error(
        "KIKI_DATA_DIR must be an absolute directory without parent traversal",
      );
    }
    return fromRoot(customRoot, "custom");
  }

  const npmTask = process.env.npm_lifecycle_event;
  if (
    process.env.KIKI_DEV === "1" ||
    npmTask === "dev" ||
    npmTask === "dev:pretty" ||
    npmTask === "text-test"
  ) {
    const repoRoot = findRepoRoot(__dirname);
    if (!repoRoot) {
      throw new Error("KIKI_DEV requires a checkout");
    }
    const name =
      process.platform === "win32"
        ? repoRoot.replaceAll("\\", "/").toLowerCase()
        : repoRoot;
    const checkout = checkoutFingerprint(name);
    const root = path.join(
      path.dirname(getInstalledRoot()),
      "kiki-dev",
      checkout,
    );
    return {
      ...fromRoot(root, "dev"),
      dcsBackups: path.join(repoRoot, ".kiki-dev", "dcs-backups"),
    };
  }

  const installedRoot = getInstalledRoot();
  return fromRoot(installedRoot, "installed");
}

// Match kiki_core::paths so standalone and managed Rio agree on the dev root.
function checkoutFingerprint(name: string): string {
  let hash = 0xcbf29ce484222325n;
  for (const byte of Buffer.from(name, "utf8")) {
    hash = BigInt.asUintN(64, (hash ^ BigInt(byte)) * 0x100000001b3n);
  }
  return hash.toString(16).padStart(16, "0");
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
    if (fs.existsSync(path.join(current, "Cargo.toml"))) {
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
    const appData = process.env.APPDATA;
    if (!appData?.trim() || !path.isAbsolute(appData)) {
      throw new Error(
        "Unable to resolve an absolute Windows app data directory",
      );
    }
    return path.join(appData, "Kiki");
  }

  const xdgDataHome = process.env.XDG_DATA_HOME;
  if (xdgDataHome?.trim()) {
    if (!path.isAbsolute(xdgDataHome)) {
      throw new Error("XDG_DATA_HOME must be an absolute directory");
    }
    return path.join(xdgDataHome, "kiki");
  }

  const home = process.env.HOME || os.homedir();
  return path.join(home, ".local", "share", "kiki");
}

import * as fs from "node:fs";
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

/** Select the original custom root for settings and Core IPC files. */
export function resolveCustomDataRoot(): string | undefined {
  const root = process.env.KIKI_DATA_DIR;
  if (!isSuppliedPath(root)) return undefined;

  validateDataRoot(root, "KIKI_DATA_DIR");
  return root;
}

function isSuppliedPath(value: string | undefined): value is string {
  return value !== undefined && /\P{White_Space}/u.test(value);
}

function windowsDrivePrefix(root: string): string | undefined {
  return /^(?:[A-Za-z]:[\\/]|\\\\\?\\[A-Za-z]:\\)/.exec(root)?.[0];
}

function validateDataRoot(root: string, variable: string): void {
  if (process.platform === "win32") {
    const localDrive = windowsDrivePrefix(root);
    if (!localDrive) {
      throw new Error(
        `${variable} must name a directory on an absolute local drive`,
      );
    }
    const prefix = localDrive;
    const verbatim = prefix.startsWith("\\\\?\\");
    const names = root.slice(prefix.length).split(verbatim ? /\\/ : /[\\/]/);
    const components = names.filter(
      (part) => part && (verbatim || part !== "."),
    );
    if (
      !components.length ||
      components.some((part) => /[/:]|[ .]$/.test(part))
    ) {
      throw new Error(
        `${variable} must use valid application directory names without parent traversal`,
      );
    }
  } else {
    const parts = root.split("/");
    if (
      !root.startsWith("/") ||
      parts.includes("..") ||
      !parts.some((part) => part && part !== ".")
    ) {
      throw new Error(
        `${variable} must be an absolute application directory without parent traversal`,
      );
    }
  }
}

export function resolveAppPaths(): AppPaths {
  const customRoot = resolveCustomDataRoot();
  if (customRoot) return fromRoot(customRoot, "custom");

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
    const canonical = fs.realpathSync.native(repoRoot);
    const name =
      process.platform === "win32" ? windowsCheckoutName(canonical) : canonical;
    const checkout = checkoutFingerprint(name);
    const root =
      process.platform === "darwin"
        ? darwinDevelopmentRoot(checkout)
        : path.join(path.dirname(getInstalledRoot()), "kiki-dev", checkout);
    return {
      ...fromRoot(root, "dev"),
      dcsBackups: path.join(repoRoot, ".kiki-dev", "dcs-backups"),
    };
  }

  const installedRoot = getInstalledRoot();
  return fromRoot(installedRoot, "installed");
}

function windowsCheckoutName(name: string): string {
  const normalized = name.replaceAll("\\", "/").toLowerCase();
  if (normalized.startsWith("//?/unc/")) return "//" + normalized.slice(8);
  return normalized.startsWith("//?/") ? normalized.slice(4) : normalized;
}

function darwinDevelopmentRoot(checkout: string): string {
  const xdg = process.env.XDG_DATA_HOME;
  const home = isSuppliedPath(xdg) ? xdg : process.env.HOME;
  if (!isSuppliedPath(home)) {
    throw new Error(
      "Unable to resolve an absolute development profile directory",
    );
  }
  const root = `${home}/.kd-${checkout}`;
  validateDataRoot(root, "Development profile directory");
  return root;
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
  // Keep existing checkouts on the same fingerprint when both markers are present.
  return (
    findMarkedRoot(startDir, "rio/package.json") ??
    findMarkedRoot(startDir, "kiki-rio/go.mod")
  );
}

function findMarkedRoot(startDir: string, marker: string): string | null {
  let current = startDir;

  while (true) {
    if (
      fs
        .statSync(path.join(current, "Cargo.toml"), { throwIfNoEntry: false })
        ?.isFile() &&
      fs
        .statSync(path.join(current, marker), {
          throwIfNoEntry: false,
        })
        ?.isFile()
    ) {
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
    if (!isSuppliedPath(appData) || !windowsDrivePrefix(appData)) {
      throw new Error(
        "Unable to resolve an absolute Windows app data directory",
      );
    }
    const root = appData + "\\Kiki";
    validateDataRoot(root, "APPDATA");
    return path.win32.normalize(root);
  }

  const xdgDataHome = process.env.XDG_DATA_HOME;
  if (isSuppliedPath(xdgDataHome)) {
    const root = xdgDataHome + "/kiki";
    validateDataRoot(root, "XDG_DATA_HOME");
    return path.posix.normalize(root);
  }

  const home = process.env.HOME;
  if (!isSuppliedPath(home)) {
    throw new Error(
      "Unable to resolve the Unix app data directory without HOME",
    );
  }
  const root = home + "/.local/share/kiki";
  validateDataRoot(root, "HOME");
  return path.posix.normalize(root);
}

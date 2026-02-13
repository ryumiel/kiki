import * as fs from "fs";
import * as os from "os";
import * as path from "path";
import * as dotenv from "dotenv";

export interface AppPaths {
  root: string;
  config: string;
  logs: string;
  dcsBackups: string;
  runtime: string;
  mode: "dev" | "installed" | "custom";
}

export function resolveAppPaths(): AppPaths {
  const customRoot = process.env.JARVIS_DATA_DIR?.trim();
  if (customRoot) {
    return fromRoot(customRoot, "custom");
  }

  if (process.env.JARVIS_DEV === "1") {
    const repoRoot = findRepoRoot(__dirname);
    if (repoRoot) {
      const devRoot = path.join(repoRoot, ".jarvis-dev");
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

export function loadEnvFile(paths: AppPaths): void {
  const envPath = path.join(paths.config, ".env");
  if (fs.existsSync(envPath)) {
    dotenv.config({ path: envPath });
  }
}

function fromRoot(root: string, mode: "dev" | "installed" | "custom"): AppPaths {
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
    return path.join(appData, "Jarvis");
  }

  const xdgDataHome = process.env.XDG_DATA_HOME?.trim();
  if (xdgDataHome) {
    return path.join(xdgDataHome, "jarvis");
  }

  const home = process.env.HOME || os.homedir();
  return path.join(home, ".local", "share", "jarvis");
}

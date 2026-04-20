import { spawn } from "node:child_process";
import { resolve } from "node:path";

const CDP_URL = process.env.CDP_ENDPOINT_URL ?? "http://127.0.0.1:9222";
const CDP_VERSION_URL = `${CDP_URL}/json/version`;
const STARTUP_TIMEOUT_MS = Number(process.env.E2E_CDP_TIMEOUT_MS ?? "90000");

async function sleep(ms: number): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, ms));
}

async function isCdpReady(): Promise<boolean> {
  try {
    const response = await fetch(CDP_VERSION_URL, { method: "GET" });
    return response.ok;
  } catch {
    return false;
  }
}

function startTauriDev() {
  // Run from repo root (parent of desktop/) so cargo finds the Tauri workspace
  const repoRoot = resolve(process.cwd(), "..");
  return spawn("cmd.exe", ["/c", "cargo tauri dev"], {
    cwd: repoRoot,
    stdio: "ignore",
    windowsHide: true,
    env: { ...process.env, KIKI_DISABLE_JOYSTICK_LISTENER: "1" },
  });
}

async function stopProcessTree(pid: number): Promise<void> {
  if (!Number.isFinite(pid) || pid <= 0) {
    return;
  }

  if (process.platform === "win32") {
    await new Promise<void>((resolve) => {
      const killer = spawn("taskkill", ["/PID", String(pid), "/T", "/F"], {
        stdio: "ignore",
        windowsHide: true,
      });
      killer.once("exit", () => resolve());
      killer.once("error", () => resolve());
    });
    return;
  }

  try {
    process.kill(pid, "SIGTERM");
  } catch {
    // Process already exited.
  }
}

export default async function globalSetup() {
  process.env.CDP_ENDPOINT_URL = CDP_URL;
  let startedProcess: ReturnType<typeof startTauriDev> | null = null;

  if (await isCdpReady()) {
    return undefined;
  }

  startedProcess = startTauriDev();

  const startedAt = Date.now();
  while (Date.now() - startedAt < STARTUP_TIMEOUT_MS) {
    if (await isCdpReady()) {
      break;
    }
    if (startedProcess.exitCode !== null) {
      throw new Error(
        `Tauri dev exited early with code ${startedProcess.exitCode}.`,
      );
    }
    await sleep(1000);
  }

  if (!(await isCdpReady())) {
    if (startedProcess) {
      await stopProcessTree(startedProcess.pid ?? -1);
    }
    throw new Error(
      `CDP endpoint not ready at ${CDP_URL} within ${STARTUP_TIMEOUT_MS}ms. ` +
        "Verify Tauri dev startup and CDP availability.",
    );
  }

  return async () => {
    if (startedProcess && startedProcess.exitCode === null) {
      await stopProcessTree(startedProcess.pid ?? -1);
    }
  };
}

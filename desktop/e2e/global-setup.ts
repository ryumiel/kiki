import { type ChildProcess, spawn } from "node:child_process";
import { mkdir, mkdtemp, open, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const CDP_URL = process.env.CDP_ENDPOINT_URL ?? "http://127.0.0.1:9222";
const CDP_VERSION_URL = `${CDP_URL}/json/version`;
const STARTUP_TIMEOUT_MS = Number(process.env.E2E_CDP_TIMEOUT_MS ?? "90000");
const RESULTS_DIR = resolve(process.cwd(), "test-results");
const STDOUT_LOG_PATH = join(RESULTS_DIR, "tauri-e2e.stdout.log");
const STDERR_LOG_PATH = join(RESULTS_DIR, "tauri-e2e.stderr.log");
const LOG_TAIL_BYTES = 8 * 1024;

type LaunchResources = {
  profileDir: string;
  stdoutLogPath: string;
  stderrLogPath: string;
};

type TauriLaunch = LaunchResources & {
  process: ChildProcess;
  spawnError: Error | null;
};

type ProcessTreeStopResult = {
  stopped: boolean;
  warning?: string;
};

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

async function createLaunchResources(): Promise<LaunchResources> {
  await mkdir(RESULTS_DIR, { recursive: true });
  await Promise.all([
    writeFile(STDOUT_LOG_PATH, ""),
    writeFile(STDERR_LOG_PATH, ""),
  ]);

  return {
    profileDir: await mkdtemp(join(tmpdir(), "kiki-webview2-e2e-")),
    stdoutLogPath: STDOUT_LOG_PATH,
    stderrLogPath: STDERR_LOG_PATH,
  };
}

async function startTauriDev(resources: LaunchResources): Promise<TauriLaunch> {
  // Run from repo root (parent of desktop/) so cargo finds the Tauri workspace
  const repoRoot = resolve(process.cwd(), "..");
  const stdoutLog = await open(resources.stdoutLogPath, "w");

  try {
    const stderrLog = await open(resources.stderrLogPath, "w");
    try {
      const tauriProcess = spawn("cmd.exe", ["/c", "cargo tauri dev"], {
        cwd: repoRoot,
        stdio: ["ignore", stdoutLog.fd, stderrLog.fd],
        windowsHide: true,
        env: {
          ...process.env,
          KIKI_DISABLE_JOYSTICK_LISTENER: "1",
          WEBVIEW2_USER_DATA_FOLDER: resources.profileDir,
        },
      });
      const launch: TauriLaunch = {
        ...resources,
        process: tauriProcess,
        spawnError: null,
      };
      tauriProcess.once("error", (error) => {
        launch.spawnError = error;
      });
      return launch;
    } finally {
      try {
        await stderrLog.close();
      } catch (error) {
        console.warn(`[e2e] log handle warning: ${errorMessage(error)}`);
      }
    }
  } finally {
    try {
      await stdoutLog.close();
    } catch (error) {
      console.warn(`[e2e] log handle warning: ${errorMessage(error)}`);
    }
  }
}

async function stopProcessTree(
  processToStop: ChildProcess,
): Promise<ProcessTreeStopResult> {
  const pid = processToStop.pid;
  if (pid === undefined || !Number.isFinite(pid) || pid <= 0) {
    return { stopped: true };
  }

  if (processToStop.exitCode !== null) {
    return { stopped: true };
  }

  if (process.platform === "win32") {
    return new Promise<ProcessTreeStopResult>((resolve) => {
      let killer: ChildProcess;
      try {
        killer = spawn("taskkill", ["/PID", String(pid), "/T", "/F"], {
          stdio: "ignore",
          windowsHide: true,
        });
      } catch (error) {
        resolve({
          stopped: processToStop.exitCode !== null,
          warning: `taskkill could not start for PID ${pid}: ${errorMessage(error)}`,
        });
        return;
      }
      killer.once("error", (error) => {
        resolve({
          stopped: processToStop.exitCode !== null,
          warning: `taskkill failed for PID ${pid}: ${errorMessage(error)}`,
        });
      });
      killer.once("exit", (code) => {
        if (code === 0) {
          resolve({ stopped: true });
          return;
        }
        resolve({
          stopped: processToStop.exitCode !== null,
          warning:
            `taskkill exited with code ${code ?? "unknown"} for PID ${pid}` +
            (processToStop.exitCode !== null
              ? " after the process had already exited."
              : "."),
        });
      });
    });
  }

  try {
    process.kill(pid, "SIGTERM");
    return { stopped: true };
  } catch {
    return {
      stopped: processToStop.exitCode !== null,
      warning: `could not stop PID ${pid}`,
    };
  }
}

async function removeOwnedProfile(profileDir: string): Promise<void> {
  await rm(profileDir, {
    recursive: true,
    force: true,
    maxRetries: 3,
    retryDelay: 250,
  });
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

async function tailLog(path: string): Promise<string> {
  let logHandle: Awaited<ReturnType<typeof open>> | null = null;
  try {
    logHandle = await open(path, "r");
    const { size } = await logHandle.stat();
    const bytesToRead = Math.min(size, LOG_TAIL_BYTES);
    if (bytesToRead === 0) {
      return "(empty)";
    }

    const tail = Buffer.alloc(bytesToRead);
    const { bytesRead } = await logHandle.read(
      tail,
      0,
      bytesToRead,
      size - bytesToRead,
    );
    return tail.toString("utf8", 0, bytesRead);
  } catch (error) {
    return `(unavailable: ${errorMessage(error)})`;
  } finally {
    try {
      await logHandle?.close();
    } catch (error) {
      console.warn(`[e2e] log handle warning: ${errorMessage(error)}`);
    }
  }
}

async function startupFailure(
  message: string,
  resources: LaunchResources,
): Promise<Error> {
  const [stdoutTail, stderrTail] = await Promise.all([
    tailLog(resources.stdoutLogPath),
    tailLog(resources.stderrLogPath),
  ]);
  return new Error(
    `${message}\nStartup logs:\n` +
      `stdout: ${resources.stdoutLogPath}\n${stdoutTail}\n` +
      `stderr: ${resources.stderrLogPath}\n${stderrTail}`,
  );
}

async function cleanupLaunch(launch: TauriLaunch): Promise<void> {
  const cleanupErrors: string[] = [];

  const stopResult = await stopProcessTree(launch.process);
  if (stopResult.warning) {
    cleanupErrors.push(`process tree: ${stopResult.warning}`);
  }
  if (!stopResult.stopped) {
    cleanupErrors.push(
      "WebView2 profile retained because the process tree was not confirmed stopped",
    );
    console.warn(`[e2e] cleanup warning: ${cleanupErrors.join("; ")}`);
    return;
  }

  try {
    await removeOwnedProfile(launch.profileDir);
  } catch (error) {
    cleanupErrors.push(`WebView2 profile: ${errorMessage(error)}`);
  }

  if (cleanupErrors.length > 0) {
    console.warn(`[e2e] cleanup warning: ${cleanupErrors.join("; ")}`);
  }
}

async function cleanupResourcesAfterLaunchFailure(
  resources: LaunchResources,
): Promise<void> {
  try {
    await removeOwnedProfile(resources.profileDir);
  } catch (error) {
    console.warn(
      `[e2e] cleanup warning: WebView2 profile: ${errorMessage(error)}`,
    );
  }
}

export default async function globalSetup() {
  process.env.CDP_ENDPOINT_URL = CDP_URL;

  if (await isCdpReady()) {
    return undefined;
  }

  const resources = await createLaunchResources();
  let launch: TauriLaunch;
  try {
    launch = await startTauriDev(resources);
  } catch (error) {
    await cleanupResourcesAfterLaunchFailure(resources);
    throw await startupFailure(
      `Tauri dev failed to start: ${errorMessage(error)}.`,
      resources,
    );
  }

  const startedAt = Date.now();
  while (Date.now() - startedAt < STARTUP_TIMEOUT_MS) {
    if (await isCdpReady()) {
      break;
    }
    if (launch.spawnError) {
      await cleanupLaunch(launch);
      throw await startupFailure(
        `Tauri dev failed to spawn: ${errorMessage(launch.spawnError)}.`,
        resources,
      );
    }
    if (launch.process.exitCode !== null) {
      await cleanupLaunch(launch);
      throw await startupFailure(
        `Tauri dev exited early with code ${launch.process.exitCode}.`,
        resources,
      );
    }
    await sleep(1000);
  }

  if (!(await isCdpReady())) {
    await cleanupLaunch(launch);
    throw await startupFailure(
      `CDP endpoint not ready at ${CDP_URL} within ${STARTUP_TIMEOUT_MS}ms. ` +
        "Verify Tauri dev startup and CDP availability.",
      resources,
    );
  }

  return async () => {
    await cleanupLaunch(launch);
  };
}

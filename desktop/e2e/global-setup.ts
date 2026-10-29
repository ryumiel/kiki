import { type ChildProcess, spawn } from "node:child_process";
import { mkdir, mkdtemp, open, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const CDP_URL = process.env.CDP_ENDPOINT_URL ?? "http://127.0.0.1:9222";
const CDP_VERSION_URL = `${CDP_URL}/json/version`;
const STARTUP_TIMEOUT_MS = Number(process.env.E2E_CDP_TIMEOUT_MS ?? "90000");
const RESULTS_DIR = resolve(process.cwd(), "test-results");
const STDOUT_LOG_PATH = join(RESULTS_DIR, "tauri-e2e.stdout.log");
const STDERR_LOG_PATH = join(RESULTS_DIR, "tauri-e2e.stderr.log");
const LOG_TAIL_BYTES = 8 * 1024;
const PROCESS_QUERY_TIMEOUT_MS = 5_000;
const TASKKILL_TIMEOUT_MS = 10_000;

type LaunchResources = {
  profileDir: string;
  dataDir?: string;
  stdoutLogPath: string;
  stderrLogPath: string;
};

export type TauriLaunch = LaunchResources & {
  process: ChildProcess;
  spawnError: Error | null;
  ownedProcesses: Map<string, ProcessIdentity>;
  rootProcessIdentity: ProcessIdentity | null;
  processTreeSnapshotError: string | null;
};

type ProcessIdentity = {
  pid: number;
  creationDate: string;
};

type ProcessTreeQuiescenceSnapshot = {
  newIdentityCount: number;
  aliveIdentityCount: number;
};

type ProcessTreeStopResult = {
  stopped: boolean;
  warning?: string;
};

type ProcessTreeStopOperations = {
  platform: NodeJS.Platform;
  snapshotOwnedProcessTree: typeof snapshotOwnedProcessTree;
  terminateValidatedTrackedProcesses: typeof terminateValidatedTrackedProcesses;
  waitForTrackedProcessTreeToQuiesce: typeof waitForTrackedProcessTreeToQuiesce;
  spawnTaskkill: typeof spawn;
};

async function sleep(ms: number): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, ms));
}

async function isCdpReady(): Promise<boolean> {
  try {
    const response = await fetch(CDP_VERSION_URL, {
      method: "GET",
      signal: AbortSignal.timeout(2000),
    });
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

  const dataDir = resolve(process.cwd(), "../.kiki-dev");
  // Exclusive creation preserves dev-mode assertions and refuses ambient data.
  await mkdir(dataDir);
  let profileDir: string;
  try {
    profileDir = await mkdtemp(join(tmpdir(), "kiki-webview2-e2e-"));
  } catch (error) {
    await rm(dataDir, { recursive: true });
    throw error;
  }
  process.env.KIKI_E2E_DATA_DIR = dataDir;
  return {
    dataDir,
    profileDir,
    stdoutLogPath: STDOUT_LOG_PATH,
    stderrLogPath: STDERR_LOG_PATH,
  };
}

async function startTauriDev(resources: LaunchResources): Promise<TauriLaunch> {
  // Use the project's pinned CLI, while keeping workspace discovery at the root.
  const repoRoot = resolve(process.cwd(), "..");
  const cliPath = join(
    repoRoot,
    "desktop/node_modules/@tauri-apps/cli/tauri.js",
  );
  const stdoutLog = await open(resources.stdoutLogPath, "w");

  try {
    const stderrLog = await open(resources.stderrLogPath, "w");
    try {
      const tauriProcess = spawn(process.execPath, [cliPath, "dev"], {
        cwd: repoRoot,
        stdio: ["ignore", stdoutLog.fd, stderrLog.fd],
        windowsHide: true,
        env: {
          ...process.env,
          KIKI_DISABLE_JOYSTICK_LISTENER: "1",
          KIKI_DATA_DIR: "",
          KIKI_DEV: "1",
          CARGO_TARGET_DIR: join(repoRoot, "target"),
          WEBVIEW2_USER_DATA_FOLDER: resources.profileDir,
        },
      });
      const launch: TauriLaunch = {
        ...resources,
        process: tauriProcess,
        spawnError: null,
        ownedProcesses: new Map(),
        rootProcessIdentity: null,
        processTreeSnapshotError: null,
      };
      tauriProcess.once("error", (error) => {
        launch.spawnError = error;
      });
      await snapshotOwnedProcessTree(launch);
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

async function runPowerShell(
  script: string,
  timeoutMs = PROCESS_QUERY_TIMEOUT_MS,
): Promise<string> {
  return new Promise((resolve, reject) => {
    let stdout = "";
    let stderr = "";
    let settled = false;
    let query: ChildProcess;
    const settle = (action: () => void): void => {
      if (settled) {
        return;
      }
      settled = true;
      clearTimeout(timeout);
      action();
    };
    const timeout = setTimeout(() => {
      try {
        query.kill();
      } catch {
        // The exact helper may already have exited.
      }
      settle(() =>
        reject(
          new Error(`PowerShell process query timed out after ${timeoutMs}ms`),
        ),
      );
    }, timeoutMs);
    try {
      query = spawn(
        "powershell.exe",
        ["-NoProfile", "-NonInteractive", "-Command", script],
        { stdio: ["ignore", "pipe", "pipe"], windowsHide: true },
      );
    } catch (error) {
      settle(() => reject(error));
      return;
    }
    query.stdout?.on("data", (chunk: Buffer) => {
      stdout += chunk.toString("utf8");
    });
    query.stderr?.on("data", (chunk: Buffer) => {
      stderr += chunk.toString("utf8");
    });
    query.once("error", (error) => settle(() => reject(error)));
    query.once("close", (code) => {
      if (code === 0) {
        settle(() => resolve(stdout));
        return;
      }
      settle(() =>
        reject(
          new Error(stderr.trim() || `PowerShell exited with code ${code}`),
        ),
      );
    });
  });
}

function processIdentityKey(identity: ProcessIdentity): string {
  return `${identity.pid}|${identity.creationDate}`;
}

function mergeOwnedProcessIdentity(
  launch: TauriLaunch,
  identity: ProcessIdentity,
): boolean {
  const key = processIdentityKey(identity);
  if (launch.ownedProcesses.has(key)) {
    return false;
  }
  launch.ownedProcesses.set(key, identity);
  return true;
}

export async function snapshotOwnedProcessTree(
  launch: TauriLaunch,
  queryProcessTree: typeof runPowerShell = runPowerShell,
  platform: NodeJS.Platform = process.platform,
): Promise<void> {
  if (platform !== "win32" || launch.process.exitCode !== null) {
    return;
  }

  const rootPid = launch.process.pid;
  if (rootPid === undefined || rootPid <= 0) {
    launch.processTreeSnapshotError = "spawned process did not report a PID";
    return;
  }

  const expectedRootCreation = launch.rootProcessIdentity?.creationDate;
  const script = [
    `$root = ${rootPid}`,
    "$processes = @(Get-CimInstance Win32_Process -ErrorAction Stop)",
    "$byPid = @{}",
    "foreach ($processInfo in $processes) { $byPid[[int]$processInfo.ProcessId] = $processInfo }",
    "if (-not $byPid.ContainsKey($root)) { throw 'root process was not available for snapshot' }",
    ...(expectedRootCreation
      ? [
          `$expectedRootCreation = '${expectedRootCreation.replaceAll("'", "''")}'`,
          "if ([string]$byPid[$root].CreationDate -ne $expectedRootCreation) { throw 'root process identity changed before snapshot' }",
        ]
      : []),
    "$pending = New-Object System.Collections.Queue",
    "$pending.Enqueue($root)",
    "$seen = @{}",
    "while ($pending.Count -gt 0) {",
    "  $processId = [int]$pending.Dequeue()",
    "  if ($seen.ContainsKey($processId)) { continue }",
    "  $seen[$processId] = $true",
    "  foreach ($processInfo in $processes | Where-Object { $_.ParentProcessId -eq $processId }) { $pending.Enqueue([int]$processInfo.ProcessId) }",
    "}",
    'foreach ($processId in $seen.Keys) { $processInfo = $byPid[$processId]; if ($null -ne $processInfo) { Write-Output "$processId|$($processInfo.CreationDate)" } }',
  ].join("; ");

  try {
    const output = await queryProcessTree(script);
    if (launch.process.exitCode !== null) {
      launch.processTreeSnapshotError =
        "root process exited during its process-tree snapshot";
      return;
    }
    const capturedIdentities: ProcessIdentity[] = [];
    for (const line of output.split(/\r?\n/)) {
      const [pidText, creationDate] = line.trim().split("|", 2);
      const pid = Number(pidText);
      if (Number.isInteger(pid) && pid > 0 && creationDate) {
        capturedIdentities.push({ pid, creationDate });
      }
    }
    const capturedRoot = capturedIdentities.find(({ pid }) => pid === rootPid);
    if (!capturedRoot) {
      launch.processTreeSnapshotError =
        "root process was missing from its snapshot";
      return;
    }
    if (
      launch.rootProcessIdentity &&
      processIdentityKey(launch.rootProcessIdentity) !==
        processIdentityKey(capturedRoot)
    ) {
      launch.processTreeSnapshotError =
        "root process identity changed before snapshot results were accepted";
      return;
    }
    if (launch.process.exitCode !== null) {
      launch.processTreeSnapshotError =
        "root process exited before its process-tree snapshot was accepted";
      return;
    }
    launch.rootProcessIdentity ??= capturedRoot;
    for (const identity of capturedIdentities) {
      mergeOwnedProcessIdentity(launch, identity);
    }
  } catch (error) {
    launch.processTreeSnapshotError = errorMessage(error);
  }
}

async function scanPostTerminationProcessTree(
  launch: TauriLaunch,
  rootPid: number,
  queryProcessTree: typeof runPowerShell = runPowerShell,
): Promise<ProcessTreeQuiescenceSnapshot> {
  const rootIdentity =
    launch.rootProcessIdentity ??
    [...launch.ownedProcesses.values()].find(({ pid }) => pid === rootPid);
  if (!rootIdentity) {
    throw new Error(
      `captured identity for root PID ${rootPid} was unavailable`,
    );
  }
  const knownProcesses = JSON.stringify([
    ...launch.ownedProcesses.values(),
  ]).replaceAll("'", "''");
  const script = [
    `$root = ${rootPid}`,
    `$rootCreation = '${rootIdentity.creationDate.replaceAll("'", "''")}'`,
    `$known = @(ConvertFrom-Json '${knownProcesses}')`,
    "$processes = @(Get-CimInstance Win32_Process -ErrorAction Stop)",
    "$byPid = @{}",
    "foreach ($processInfo in $processes) { $byPid[[int]$processInfo.ProcessId] = $processInfo }",
    "$currentRoot = $byPid[$root]",
    "if ($null -ne $currentRoot -and [string]$currentRoot.CreationDate -ne $rootCreation) { throw 'root process identity changed before post-termination snapshot' }",
    "$pending = New-Object System.Collections.Queue",
    "$pending.Enqueue($root)",
    "foreach ($knownProcess in $known) {",
    "  $currentKnownProcess = $byPid[[int]$knownProcess.pid]",
    "  if ($null -ne $currentKnownProcess -and [string]$currentKnownProcess.CreationDate -eq [string]$knownProcess.creationDate) { $pending.Enqueue([int]$knownProcess.pid) }",
    "}",
    "$visitedParents = @{}",
    "$descendants = @{}",
    "while ($pending.Count -gt 0) {",
    "  $parentProcessId = [int]$pending.Dequeue()",
    "  if ($visitedParents.ContainsKey($parentProcessId)) { continue }",
    "  $visitedParents[$parentProcessId] = $true",
    "  foreach ($processInfo in $processes | Where-Object { $_.ParentProcessId -eq $parentProcessId }) {",
    "    $processId = [int]$processInfo.ProcessId",
    '    $identityKey = "$processId|$($processInfo.CreationDate)"',
    "    if (-not $descendants.ContainsKey($identityKey)) {",
    "      $descendants[$identityKey] = [pscustomobject]@{ pid = $processId; creationDate = [string]$processInfo.CreationDate }",
    "    }",
    "    $pending.Enqueue($processId)",
    "  }",
    "}",
    '$tracked = @($known) + @($descendants.Values) | Group-Object { "$($_.pid)|$($_.creationDate)" } | ForEach-Object { $_.Group[0] }',
    'foreach ($identity in $descendants.Values) { Write-Output "D|$($identity.pid)|$($identity.creationDate)" }',
    "foreach ($identity in $tracked) {",
    "  $currentProcess = $byPid[[int]$identity.pid]",
    '  if ($null -ne $currentProcess -and [string]$currentProcess.CreationDate -eq [string]$identity.creationDate) { Write-Output "A|$($identity.pid)|$($identity.creationDate)" }',
    "}",
  ].join("; ");

  const output = await queryProcessTree(script);
  let newIdentityCount = 0;
  const aliveIdentities = new Set<string>();
  for (const line of output.split(/\r?\n/)) {
    const [status, pidText, creationDate] = line.trim().split("|", 3);
    const pid = Number(pidText);
    if (!Number.isInteger(pid) || pid <= 0 || !creationDate) {
      continue;
    }
    const identity = { pid, creationDate };
    if (status === "D" && mergeOwnedProcessIdentity(launch, identity)) {
      newIdentityCount += 1;
    } else if (status === "A") {
      aliveIdentities.add(processIdentityKey(identity));
    }
  }
  return { newIdentityCount, aliveIdentityCount: aliveIdentities.size };
}

async function waitForTrackedProcessTreeToQuiesce(
  launch: TauriLaunch,
  rootPid: number,
  scanProcessTree: typeof scanPostTerminationProcessTree = scanPostTerminationProcessTree,
  delay: typeof sleep = sleep,
): Promise<boolean> {
  if (process.platform !== "win32" || launch.processTreeSnapshotError) {
    return false;
  }
  if (launch.ownedProcesses.size === 0) {
    return false;
  }

  for (let attempt = 0; attempt < 10; attempt += 1) {
    try {
      const snapshot = await scanProcessTree(launch, rootPid);
      if (
        snapshot.newIdentityCount === 0 &&
        snapshot.aliveIdentityCount === 0
      ) {
        return true;
      }
    } catch (error) {
      launch.processTreeSnapshotError = errorMessage(error);
      return false;
    }
    if (attempt === 9) {
      break;
    }
    await delay(250);
  }
  return false;
}

export async function terminateValidatedTrackedProcesses(
  launch: TauriLaunch,
  queryProcesses: typeof runPowerShell = runPowerShell,
): Promise<void> {
  const knownProcesses = JSON.stringify([
    ...launch.ownedProcesses.values(),
  ]).replaceAll("'", "''");
  const script = [
    `$known = @(ConvertFrom-Json '${knownProcesses}')`,
    "$processes = @(Get-CimInstance Win32_Process -ErrorAction Stop)",
    "foreach ($identity in $known) {",
    "  $matchingProcess = $processes | Where-Object { $_.ProcessId -eq [int]$identity.pid -and [string]$_.CreationDate -eq [string]$identity.creationDate } | Select-Object -First 1",
    "  if ($null -ne $matchingProcess) { Stop-Process -Id ([int]$matchingProcess.ProcessId) -Force -ErrorAction SilentlyContinue }",
    "}",
  ].join("; ");

  await queryProcesses(script);
}

function terminateOwnedRoot(processToStop: ChildProcess): string | undefined {
  try {
    if (processToStop.kill()) {
      return undefined;
    }
    return "owned launcher root had already exited before direct termination";
  } catch (error) {
    return `owned launcher root could not be terminated: ${errorMessage(error)}`;
  }
}

async function taskkillFailureFallback(
  launch: TauriLaunch,
  pid: number,
  originalWarning: string,
  terminateTrackedProcesses: typeof terminateValidatedTrackedProcesses,
): Promise<ProcessTreeStopResult> {
  const warningParts = [originalWarning];
  const rootTerminationWarning = terminateOwnedRoot(launch.process);
  warningParts.push(
    rootTerminationWarning ??
      `directly terminated the definitely owned launcher root PID ${pid}`,
  );
  if (launch.ownedProcesses.size > 0) {
    try {
      await terminateTrackedProcesses(launch);
      warningParts.push(
        `attempted exact-identity termination for ${launch.ownedProcesses.size} captured process(es)`,
      );
    } catch (error) {
      warningParts.push(
        `captured process termination was unavailable: ${errorMessage(error)}`,
      );
    }
  }
  return { stopped: false, warning: warningParts.join("; ") };
}

export async function stopProcessTree(
  launch: TauriLaunch,
  operationOverrides: Partial<ProcessTreeStopOperations> = {},
): Promise<ProcessTreeStopResult> {
  const operations: ProcessTreeStopOperations = {
    platform: process.platform,
    snapshotOwnedProcessTree,
    terminateValidatedTrackedProcesses,
    waitForTrackedProcessTreeToQuiesce,
    spawnTaskkill: spawn,
    ...operationOverrides,
  };
  const processToStop = launch.process;
  const pid = processToStop.pid;
  if (pid === undefined || !Number.isFinite(pid) || pid <= 0) {
    return { stopped: true };
  }

  if (processToStop.exitCode === null) {
    await operations.snapshotOwnedProcessTree(launch);
  }

  if (processToStop.exitCode !== null) {
    if (launch.ownedProcesses.size === 0) {
      return {
        stopped: false,
        warning: `root PID ${pid} had already exited before termination; no captured process identities were available`,
      };
    }
    try {
      await operations.terminateValidatedTrackedProcesses(launch);
    } catch (error) {
      return {
        stopped: false,
        warning: `captured descendants of exited root PID ${pid} could not be terminated: ${errorMessage(error)}`,
      };
    }
    const stopped = await operations.waitForTrackedProcessTreeToQuiesce(
      launch,
      pid,
    );
    if (stopped && !launch.processTreeSnapshotError) {
      return { stopped: true };
    }
    return {
      stopped: false,
      warning: launch.processTreeSnapshotError
        ? `captured descendants of exited root PID ${pid} were terminated, but tree confirmation was unavailable: ${launch.processTreeSnapshotError}`
        : `captured descendants of exited root PID ${pid} did not reach quiescence`,
    };
  }

  if (launch.processTreeSnapshotError) {
    const warningParts = [
      `owned process tree snapshot was unavailable: ${launch.processTreeSnapshotError}`,
    ];
    const rootTerminationWarning = terminateOwnedRoot(processToStop);
    warningParts.push(
      rootTerminationWarning ??
        `directly terminated the definitely owned launcher root PID ${pid}`,
    );
    if (launch.ownedProcesses.size > 0) {
      try {
        await operations.terminateValidatedTrackedProcesses(launch);
        warningParts.push(
          `attempted exact-identity termination for ${launch.ownedProcesses.size} captured process(es)`,
        );
      } catch (error) {
        warningParts.push(
          `captured process termination was unavailable: ${errorMessage(error)}`,
        );
      }
    }
    return {
      stopped: false,
      warning: warningParts.join("; "),
    };
  }

  if (operations.platform === "win32") {
    return new Promise<ProcessTreeStopResult>((resolve) => {
      let killer: ChildProcess;
      let settled = false;
      let fallbackStarted = false;
      let timeout: ReturnType<typeof setTimeout> | undefined;
      const finish = (result: ProcessTreeStopResult): void => {
        if (settled) {
          return;
        }
        settled = true;
        if (timeout) {
          clearTimeout(timeout);
        }
        resolve(result);
      };
      const finishTaskkillFailure = async (warning: string): Promise<void> => {
        if (settled || fallbackStarted) {
          return;
        }
        fallbackStarted = true;
        if (timeout) {
          clearTimeout(timeout);
          timeout = undefined;
        }
        finish(
          await taskkillFailureFallback(
            launch,
            pid,
            warning,
            operations.terminateValidatedTrackedProcesses,
          ),
        );
      };
      try {
        killer = operations.spawnTaskkill(
          "taskkill",
          ["/PID", String(pid), "/T", "/F"],
          {
            stdio: "ignore",
            windowsHide: true,
          },
        );
      } catch (error) {
        void finishTaskkillFailure(
          `taskkill could not start for PID ${pid}: ${errorMessage(error)}`,
        );
        return;
      }
      killer.once("error", (error) => {
        void finishTaskkillFailure(
          `taskkill failed for PID ${pid}: ${errorMessage(error)}`,
        );
      });
      timeout = setTimeout(() => {
        try {
          killer.kill();
        } catch {
          // The exact taskkill helper may already have exited.
        }
        void finishTaskkillFailure(
          `taskkill timed out after ${TASKKILL_TIMEOUT_MS}ms for PID ${pid}`,
        );
      }, TASKKILL_TIMEOUT_MS);
      killer.once("exit", async (code) => {
        if (settled || fallbackStarted) {
          return;
        }
        if (timeout) {
          clearTimeout(timeout);
          timeout = undefined;
        }
        if (code !== 0) {
          await finishTaskkillFailure(
            `taskkill exited with code ${code ?? "unknown"} for PID ${pid}; tracked owned processes could not be confirmed stopped.`,
          );
          return;
        }
        const stopped = await operations.waitForTrackedProcessTreeToQuiesce(
          launch,
          pid,
        );
        if (stopped) {
          finish({ stopped: true });
          return;
        }
        finish({
          stopped: false,
          warning: launch.processTreeSnapshotError
            ? `post-termination process rescan was unavailable for PID ${pid}: ${launch.processTreeSnapshotError}`
            : `taskkill completed for PID ${pid}; tracked owned processes did not reach quiescence.`,
        });
      });
    });
  }

  try {
    process.kill(pid, "SIGTERM");
    return {
      stopped: false,
      warning: `sent SIGTERM to PID ${pid}, but process-tree confirmation is unavailable`,
    };
  } catch {
    return {
      stopped: false,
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

export async function cleanupLaunch(
  launch: TauriLaunch,
  operations: {
    stopProcessTree: typeof stopProcessTree;
    removeOwnedProfile: typeof removeOwnedProfile;
  } = { stopProcessTree, removeOwnedProfile },
): Promise<void> {
  const cleanupErrors: string[] = [];

  const stopResult = await operations.stopProcessTree(launch);
  if (stopResult.warning) {
    cleanupErrors.push(`process tree: ${stopResult.warning}`);
  }
  if (!stopResult.stopped) {
    cleanupErrors.push(
      `WebView2 profile retained because the process tree was not confirmed stopped: ${launch.profileDir}`,
    );
    throw new Error(`[e2e] cleanup failed: ${cleanupErrors.join("; ")}`);
  }

  try {
    await operations.removeOwnedProfile(launch.profileDir);
    if (launch.dataDir) await operations.removeOwnedProfile(launch.dataDir);
  } catch (error) {
    cleanupErrors.push(`WebView2 profile: ${errorMessage(error)}`);
  }

  if (cleanupErrors.length > 0) {
    throw new Error(`[e2e] cleanup failed: ${cleanupErrors.join("; ")}`);
  }
}

async function cleanupResourcesAfterLaunchFailure(
  resources: LaunchResources,
): Promise<void> {
  try {
    await removeOwnedProfile(resources.profileDir);
    if (resources.dataDir) await removeOwnedProfile(resources.dataDir);
  } catch (error) {
    console.warn(
      `[e2e] cleanup warning: WebView2 profile: ${errorMessage(error)}`,
    );
  }
}

type OwnedLaunchReadiness = {
  ready: boolean;
  spawnError: Error | null;
  exitCode: number | null;
};

export async function probeOwnedLaunchReadiness(
  launch: TauriLaunch,
  probeReadiness: typeof isCdpReady = isCdpReady,
): Promise<OwnedLaunchReadiness> {
  if (launch.spawnError || launch.process.exitCode !== null) {
    return {
      ready: false,
      spawnError: launch.spawnError,
      exitCode: launch.process.exitCode,
    };
  }

  const ready = await probeReadiness();
  return {
    ready: ready && !launch.spawnError && launch.process.exitCode === null,
    spawnError: launch.spawnError,
    exitCode: launch.process.exitCode,
  };
}

export async function requireAvailablePort(port: number): Promise<void> {
  await new Promise<void>((resolve, reject) => {
    const server = createServer();
    server.once("error", () =>
      reject(
        new Error(
          `Qualification requires an unoccupied endpoint: 127.0.0.1:${port}`,
        ),
      ),
    );
    server.listen(port, "127.0.0.1", () =>
      server.close((error) => (error ? reject(error) : resolve())),
    );
  });
}

export async function requireOwnedCdp(
  launch: TauriLaunch,
  query = runPowerShell,
  platform: NodeJS.Platform = process.platform,
): Promise<void> {
  await snapshotOwnedProcessTree(launch, query, platform);
  if (launch.processTreeSnapshotError)
    throw new Error(
      `Cannot establish CDP ownership: ${launch.processTreeSnapshotError}`,
    );
  const listener = await query(
    '$ids = @(Get-NetTCPConnection -LocalPort 9222 -State Listen -ErrorAction Stop | Select-Object -ExpandProperty OwningProcess -Unique); foreach ($id in $ids) { $p = Get-CimInstance Win32_Process -Filter "ProcessId = $id" -ErrorAction Stop; Write-Output "$($p.ProcessId)|$($p.CreationDate)" }',
  );
  const identities = listener.trim().split(/\r?\n/);
  if (
    identities.length === 0 ||
    identities.some((identity) => !launch.ownedProcesses.has(identity))
  ) {
    throw new Error(
      "CDP listener is not part of the captured owned application tree",
    );
  }
}

type NativeLifecycleOperations = {
  allocate: () => Promise<LaunchResources>;
  launch: (resources: LaunchResources) => Promise<TauriLaunch>;
  disposeResources: (resources: LaunchResources) => Promise<void>;
  disposeLaunch: (launch: TauriLaunch) => Promise<void>;
};

/** Cancellation owns in-flight allocation/launch before it may dispose anything. */
export function createNativeLifecycle(operations: NativeLifecycleOperations) {
  let cancelled = false;
  let resources: LaunchResources | undefined;
  let launch: TauriLaunch | undefined;
  let pending: Promise<TauriLaunch | undefined> | undefined;
  let cleanupPromise: Promise<void> | undefined;
  return {
    get cancelled() {
      return cancelled;
    },
    start() {
      pending ??= (async () => {
        if (cancelled) return undefined;
        resources = await operations.allocate();
        if (cancelled) return undefined;
        launch = await operations.launch(resources);
        return launch;
      })();
      return pending;
    },
    cleanup() {
      cancelled = true;
      cleanupPromise ??= (async () => {
        // Setup reports startup errors; teardown still owns any acquired resources.
        try {
          await pending;
        } catch {
          /* Continue with resource cleanup. */
        }
        if (launch) await operations.disposeLaunch(launch);
        else if (resources) await operations.disposeResources(resources);
      })();
      return cleanupPromise;
    },
  };
}

let activeLifecycle: ReturnType<typeof createNativeLifecycle> | undefined;
let activeSetup: Promise<void> | undefined;

/** Playwright registers this separate teardown task before invoking global setup. */
export async function teardownNativeQualification() {
  try {
    await activeLifecycle?.cleanup();
  } finally {
    // Also join bounded readiness probes before the runner may exit.
    await activeSetup?.catch(() => undefined);
  }
}

export default function globalSetup() {
  const lifecycle = createNativeLifecycle({
    allocate: createLaunchResources,
    launch: startTauriDev,
    disposeResources: cleanupResourcesAfterLaunchFailure,
    disposeLaunch: cleanupLaunch,
  });
  activeLifecycle = lifecycle;
  activeSetup = runNativeSetup(lifecycle);
  return activeSetup;
}

async function runNativeSetup(
  lifecycle: ReturnType<typeof createNativeLifecycle>,
) {
  if (process.platform !== "win32")
    throw new Error(
      "Native desktop CDP qualification requires Windows; use test:e2e:browser for presentation checks",
    );
  if (CDP_URL !== "http://127.0.0.1:9222")
    throw new Error(
      "Native qualification requires the checkout's fixed loopback CDP endpoint",
    );
  process.env.CDP_ENDPOINT_URL = CDP_URL;
  await requireAvailablePort(9222);
  await requireAvailablePort(1420);
  let launch: TauriLaunch | undefined;
  try {
    launch = await lifecycle.start();
    if (!launch || lifecycle.cancelled)
      throw new Error("Native startup cancelled");
    if (process.env.KIKI_E2E_INJECT_FAILURE === "startup")
      throw await startupFailure("Intentional native startup failure", launch);
    const startedAt = Date.now();
    while (
      !lifecycle.cancelled &&
      Date.now() - startedAt < STARTUP_TIMEOUT_MS
    ) {
      if (launch.process.exitCode === null)
        await snapshotOwnedProcessTree(launch);
      if (lifecycle.cancelled) break;
      const readiness = await probeOwnedLaunchReadiness(launch);
      if (lifecycle.cancelled) break;
      if (readiness.spawnError)
        throw await startupFailure(
          `Tauri dev failed to spawn: ${errorMessage(readiness.spawnError)}.`,
          launch,
        );
      if (readiness.exitCode !== null)
        throw await startupFailure(
          `Tauri dev exited early with code ${readiness.exitCode}.`,
          launch,
        );
      if (readiness.ready) {
        await requireOwnedCdp(launch);
        if (lifecycle.cancelled) break;
        return;
      }
      await sleep(1000);
    }
    throw await startupFailure(
      lifecycle.cancelled
        ? "Native startup cancelled"
        : `CDP endpoint not ready at ${CDP_URL} within ${STARTUP_TIMEOUT_MS}ms. Verify Tauri dev startup and CDP availability.`,
      launch,
    );
  } catch (error) {
    await lifecycle.cleanup();
    throw error;
  }
}

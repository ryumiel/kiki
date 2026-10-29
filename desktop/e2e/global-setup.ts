import { type ChildProcess, spawn } from "node:child_process";
import { mkdir, mkdtemp, open, rm, writeFile } from "node:fs/promises";
import { createServer, type Server } from "node:net";
import { tmpdir } from "node:os";
import { isAbsolute, join, resolve } from "node:path";

function cdpUrl(): string {
  const url = process.env.CDP_ENDPOINT_URL;
  if (!url)
    throw new Error("Native qualification has no allocated CDP endpoint");
  return url;
}
const STARTUP_TIMEOUT_MS = Number(process.env.E2E_CDP_TIMEOUT_MS ?? "90000");
const RESULTS_DIR = resolve(process.cwd(), "test-results");
const STDOUT_LOG_PATH = join(RESULTS_DIR, "tauri-e2e.stdout.log");
const STDERR_LOG_PATH = join(RESULTS_DIR, "tauri-e2e.stderr.log");
const LOG_TAIL_BYTES = 8 * 1024;
const PROCESS_QUERY_TIMEOUT_MS = 5_000;
const TASKKILL_TIMEOUT_MS = 10_000;

type ListenerRole = "frontend" | "cdp" | "hmr";
type ListenerObservation = {
  port: number | null;
  state: "unknown" | "absent" | "pending" | "owned" | "foreign";
  owners: (ProcessIdentity & { state: "pending" | "owned" | "foreign" })[];
  truncated: boolean;
};
type WebViewObservation = ProcessIdentity & {
  parentPid: number;
  name: "msedgewebview2.exe";
  argumentsAvailable: boolean;
  remotePorts: number[];
  remotePortsTruncated: boolean;
  processType: string;
  profileMatch: "match" | "mismatch" | "unavailable";
  profileComparison: "literal-path";
  listenerPorts: number[];
};
type NativeReadinessObservation = {
  listenerQuery: "unknown" | "complete" | "incomplete" | "failed";
  listeners: Record<ListenerRole, ListenerObservation>;
  webviews: {
    state: "unknown" | "observed";
    records: WebViewObservation[];
    truncated: boolean;
    listenerPortCoverage: "selected-only";
  };
  probe: {
    attempts: number;
    state: "not-attempted" | "pending" | "ok" | "http-error" | "error";
    httpStatus?: number;
    errorClass?: string;
    errorCode?: string;
  };
};

function unknownListener(port?: number): ListenerObservation {
  return { port: port ?? null, state: "unknown", owners: [], truncated: false };
}
function unknownListeners(
  launch: LaunchResources,
): Record<ListenerRole, ListenerObservation> {
  return {
    frontend: unknownListener(launch.endpoints?.frontendPort),
    cdp: unknownListener(launch.endpoints?.cdpPort),
    hmr: unknownListener(launch.endpoints?.hmrPort),
  };
}
function observeReadiness(launch: LaunchResources): NativeReadinessObservation {
  launch.readinessObservation ??= {
    listenerQuery: "unknown",
    listeners: unknownListeners(launch),
    webviews: {
      state: "unknown",
      records: [],
      truncated: false,
      listenerPortCoverage: "selected-only",
    },
    probe: { attempts: 0, state: "not-attempted" },
  };
  return launch.readinessObservation;
}
function probeError(error: unknown): {
  errorClass: string;
  errorCode?: string;
} {
  try {
    const name =
      error instanceof Error || error instanceof DOMException ? error.name : "";
    const errorClass = [
      "Error",
      "TypeError",
      "AbortError",
      "TimeoutError",
    ].includes(name)
      ? name
      : "unknown";
    const cause = error instanceof Error ? error.cause : undefined;
    const code =
      cause && typeof cause === "object" && "code" in cause
        ? cause.code
        : undefined;
    return {
      errorClass,
      ...(typeof code === "string" &&
      [
        "ECONNREFUSED",
        "ECONNRESET",
        "ETIMEDOUT",
        "UND_ERR_CONNECT_TIMEOUT",
        "UND_ERR_SOCKET",
      ].includes(code)
        ? { errorCode: code }
        : {}),
    };
  } catch {
    return { errorClass: "unknown" };
  }
}
function utcIdentity(value: string): string {
  return /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{1,7}Z$/.test(value) &&
    Number.isFinite(Date.parse(value))
    ? value
    : "unknown";
}
function readSnapshotDiagnostics(
  launch: TauriLaunch,
  lines: string[],
  processes: Map<string, ProcessIdentity>,
): boolean {
  const observation = observeReadiness(launch);
  let metadata: Record<string, unknown>;
  try {
    const line = lines.find((line) => line.startsWith("DIAGNOSTIC|"));
    if (!line) return false;
    const parsed: unknown = JSON.parse(line.slice("DIAGNOSTIC|".length));
    if (!parsed || typeof parsed !== "object") return false;
    metadata = parsed as Record<string, unknown>;
  } catch {
    return false;
  }
  observation.listenerQuery =
    metadata.complete === true ? "complete" : "incomplete";
  if (!Array.isArray(metadata.webviews)) return metadata.complete === true;
  observation.webviews.state = "observed";
  observation.webviews.truncated =
    metadata.webviewsTruncated === true || metadata.webviews.length > 8;
  for (const input of metadata.webviews.slice(0, 8)) {
    if (!input || typeof input !== "object") continue;
    const row = input as Record<string, unknown>;
    const pid = row.pid;
    const parentPid = row.parentPid;
    const creationDate =
      typeof row.creationDate === "string" ? row.creationDate : "";
    if (
      typeof row.name !== "string" ||
      row.name.toLowerCase() !== "msedgewebview2.exe" ||
      typeof pid !== "number" ||
      !Number.isInteger(pid) ||
      pid <= 0 ||
      typeof parentPid !== "number" ||
      !processes.has(processIdentityKey({ pid, creationDate })) ||
      utcIdentity(creationDate) === "unknown" ||
      !Number.isInteger(parentPid) ||
      parentPid <= 0 ||
      ![...processes.values()].some((process) => process.pid === parentPid) ||
      observation.webviews.records.some(
        (record) => record.pid === pid && record.creationDate === creationDate,
      )
    )
      continue;
    const argumentsAvailable = row.argumentsAvailable === true;
    const remotePorts =
      argumentsAvailable && Array.isArray(row.remotePorts)
        ? row.remotePorts
            .slice(-4)
            .filter(
              (port): port is number =>
                typeof port === "number" &&
                Number.isInteger(port) &&
                port > 0 &&
                port < 65536,
            )
        : [];
    let processType = "unknown";
    let profileMatch: WebViewObservation["profileMatch"] = "unavailable";
    if (argumentsAvailable) {
      processType = "other";
      if (
        typeof row.processType === "string" &&
        [
          "browser",
          "renderer",
          "gpu-process",
          "utility",
          "crashpad-handler",
          "unknown",
        ].includes(row.processType)
      ) {
        processType = row.processType;
      }
      if (row.profileMatch === "match" || row.profileMatch === "mismatch") {
        profileMatch = row.profileMatch;
      }
    }
    observation.webviews.records.push({
      pid,
      parentPid,
      creationDate,
      name: "msedgewebview2.exe",
      argumentsAvailable,
      remotePorts,
      remotePortsTruncated:
        row.remotePortsTruncated === true ||
        (Array.isArray(row.remotePorts) && row.remotePorts.length > 4),
      processType,
      profileMatch,
      profileComparison: "literal-path",
      listenerPorts: [],
    });
  }
  return metadata.complete === true;
}

type LaunchResources = {
  readinessObservation?: NativeReadinessObservation;
  profileDir: string;
  dataDir?: string;
  endpoints?: NativeEndpoints;
  stdoutLogPath: string;
  stderrLogPath: string;
};

export type TauriLaunch = LaunchResources & {
  process: ChildProcess;
  spawnError: Error | null;
  ownedProcesses: Map<string, ProcessIdentity>;
  rootProcessIdentity: ProcessIdentity | null;
  processTreeSnapshotError: string | null;
  rootIdentityInvalidated?: boolean;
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

async function isCdpReady(launch: TauriLaunch): Promise<boolean> {
  const observation = observeReadiness(launch);
  const attempts = Math.min(observation.probe.attempts + 1, 1_000_000);
  observation.probe = { attempts, state: "pending" };
  try {
    const response = await fetch(`${cdpUrl()}/json/version`, {
      method: "GET",
      signal: AbortSignal.timeout(2000),
    });
    observation.probe = {
      attempts,
      state: response.ok ? "ok" : "http-error",
      httpStatus: response.status,
    };
    return response.ok;
  } catch (error) {
    observation.probe = { attempts, state: "error", ...probeError(error) };
    return false;
  }
}

type NativeEndpoints = {
  frontendPort: number;
  cdpPort: number;
  hmrPort: number;
  frontendUrl: string;
  cdpUrl: string;
  release: (ports?: number[]) => Promise<void>;
};

export async function reserveNativeEndpoints(
  cdpPort = 0,
): Promise<NativeEndpoints> {
  if (!Number.isInteger(cdpPort) || cdpPort < 0 || cdpPort > 65535)
    throw new Error("Invalid native qualification CDP port");
  const reservations = new Map<number, Server>();
  const release = async (ports = [...reservations.keys()]) => {
    await Promise.all(
      ports.map(async (port) => {
        const server = reservations.get(port);
        if (!server) return;
        reservations.delete(port);
        await new Promise<void>((resolve, reject) =>
          server.close((error) => (error ? reject(error) : resolve())),
        );
      }),
    );
  };
  const reserve = async (port: number): Promise<number> => {
    const server = createServer((socket) => socket.destroy());
    await new Promise<void>((resolve, reject) => {
      server.once("error", () =>
        reject(
          new Error(
            `Qualification requires an unoccupied endpoint: 127.0.0.1:${port}`,
          ),
        ),
      );
      server.listen(port, "127.0.0.1", resolve);
    });
    const address = server.address();
    if (!address || typeof address === "string")
      throw new Error("Missing reserved endpoint");
    reservations.set(address.port, server);
    return address.port;
  };
  try {
    const frontendPort = await reserve(0);
    const selectedCdpPort = await reserve(cdpPort);
    const hmrPort = await reserve(0);
    return {
      frontendPort,
      cdpPort: selectedCdpPort,
      hmrPort,
      frontendUrl: `http://127.0.0.1:${frontendPort}`,
      cdpUrl: `http://127.0.0.1:${selectedCdpPort}`,
      release,
    };
  } catch (error) {
    await release();
    throw error;
  }
}

async function recordNativePhase(
  resources: LaunchResources,
  phase: string,
  rootIdentity?: ProcessIdentity,
): Promise<void> {
  if (!resources.endpoints)
    throw new Error("Missing allocated native endpoints");
  const { release: _release, ...endpoints } = resources.endpoints;
  const record =
    JSON.stringify(
      {
        phase,
        ...endpoints,
        rootIdentity,
        dataDir: resources.dataDir,
        profileDir: resources.profileDir,
      },
      null,
      2,
    ) + "\n";
  await writeFile(join(RESULTS_DIR, "native-endpoints.json"), record);
}

export async function createOwnedDataDirectory(
  defaultDataDir: string,
  customDataDir?: string,
): Promise<string> {
  let dataDir = defaultDataDir;
  if (customDataDir?.trim()) {
    if (!isAbsolute(customDataDir))
      throw new Error("Native qualification KIKI_DATA_DIR must be absolute");
    dataDir = resolve(customDataDir);
  }
  await mkdir(dataDir);
  return dataDir;
}

async function createLaunchResources(): Promise<LaunchResources> {
  await mkdir(RESULTS_DIR, { recursive: true });
  await Promise.all([
    writeFile(STDOUT_LOG_PATH, ""),
    writeFile(STDERR_LOG_PATH, ""),
  ]);
  const dataDir = await createOwnedDataDirectory(
    resolve(process.cwd(), "../.kiki-dev"),
    process.env.KIKI_DATA_DIR,
  );
  let profileDir: string | undefined;
  let endpoints: NativeEndpoints | undefined;
  try {
    profileDir = await mkdtemp(join(tmpdir(), "kiki-webview2-e2e-"));
    endpoints = await reserveNativeEndpoints(
      Number(process.env.KIKI_E2E_TEST_CDP_PORT ?? "0"),
    );
    process.env.KIKI_E2E_DATA_DIR = dataDir;
    process.env.CDP_ENDPOINT_URL = endpoints.cdpUrl;
    process.env.KIKI_E2E_FRONTEND_URL = endpoints.frontendUrl;
    const resources = {
      dataDir,
      profileDir,
      endpoints,
      stdoutLogPath: STDOUT_LOG_PATH,
      stderrLogPath: STDERR_LOG_PATH,
    };
    await recordNativePhase(resources, "allocated");
    return resources;
  } catch (error) {
    await endpoints?.release();
    if (profileDir) await removeOwnedProfile(profileDir);
    await removeOwnedProfile(dataDir);
    throw error;
  }
}

export async function startTauriDev(
  resources: LaunchResources,
  operations = { spawnNative: spawn, snapshotOwnedProcessTree },
): Promise<TauriLaunch> {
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
      if (!resources.endpoints)
        throw new Error("Missing native endpoint reservation");
      if (!resources.dataDir)
        throw new Error("Missing owned native data directory");
      const tauriProcess = operations.spawnNative(
        process.execPath,
        [
          resolve(process.cwd(), "e2e/native-launcher.mjs"),
          cliPath,
          JSON.stringify({
            build: {
              devUrl: resources.endpoints.frontendUrl,
              beforeDevCommand: "",
            },
          }),
          join(repoRoot, "desktop/node_modules/vite/bin/vite.js"),
          join(repoRoot, "desktop"),
        ],
        {
          cwd: repoRoot,
          stdio: ["ignore", stdoutLog.fd, stderrLog.fd, "ipc"],
          detached: true,
          windowsHide: true,
          env: {
            ...process.env,
            KIKI_DISABLE_JOYSTICK_LISTENER: "1",
            KIKI_DATA_DIR: resources.dataDir,
            KIKI_DEV: "1",
            CARGO_TARGET_DIR: join(repoRoot, "target"),
            WEBVIEW2_USER_DATA_FOLDER: resources.profileDir,
            WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${resources.endpoints.cdpPort}`,
            KIKI_E2E_FRONTEND_PORT: String(resources.endpoints.frontendPort),
            KIKI_E2E_HMR_PORT: String(resources.endpoints.hmrPort),
          },
        },
      );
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
      tauriProcess.on("message", (message) => {
        if (
          typeof message === "object" &&
          message !== null &&
          "type" in message &&
          message.type === "application-exit"
        )
          launch.spawnError = new Error(
            "Owned native application launcher exited before teardown",
          );
      });
      await operations.snapshotOwnedProcessTree(launch);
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
  if (
    platform !== "win32" ||
    launch.process.exitCode !== null ||
    launch.rootIdentityInvalidated
  ) {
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
          "if ($byPid[$root].CreationDate.ToUniversalTime().ToString('o') -ne $expectedRootCreation) { throw 'root process identity changed before snapshot' }",
        ]
      : []),
    "$pending = New-Object System.Collections.Queue",
    "$pending.Enqueue($root)",
    "$seen = @{}",
    "while ($pending.Count -gt 0) {",
    "  $processId = [int]$pending.Dequeue()",
    "  if ($seen.ContainsKey($processId)) { continue }",
    "  $seen[$processId] = $true",
    "  foreach ($processInfo in $processes | Where-Object { $_.ParentProcessId -eq $processId -and $_.CreationDate -ge $byPid[$processId].CreationDate }) { $pending.Enqueue([int]$processInfo.ProcessId) }",
    "}",
    `foreach ($processId in $seen.Keys) { $processInfo = $byPid[$processId]; if ($null -ne $processInfo) { Write-Output "$processId|$($processInfo.CreationDate.ToUniversalTime().ToString('o'))" } }`,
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
      launch.rootIdentityInvalidated = true;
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
    // Only a complete, accepted snapshot of this still-live exact root supersedes an interrupted observation.
    launch.processTreeSnapshotError = null;
    for (const identity of capturedIdentities) {
      mergeOwnedProcessIdentity(launch, identity);
    }
  } catch (error) {
    launch.processTreeSnapshotError = errorMessage(error);
    if (
      launch.processTreeSnapshotError.includes(
        "root process identity changed before snapshot",
      )
    )
      launch.rootIdentityInvalidated = true;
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
    "if ($null -ne $currentRoot -and $currentRoot.CreationDate.ToUniversalTime().ToString('o') -ne $rootCreation) { throw 'root process identity changed before post-termination snapshot' }",
    "$pending = New-Object System.Collections.Queue",
    "$pending.Enqueue($root)",
    "foreach ($knownProcess in $known) {",
    "  $currentKnownProcess = $byPid[[int]$knownProcess.pid]",
    "  if ($null -ne $currentKnownProcess -and $currentKnownProcess.CreationDate.ToUniversalTime().ToString('o') -eq [string]$knownProcess.creationDate) { $pending.Enqueue([int]$knownProcess.pid) }",
    "}",
    "$visitedParents = @{}",
    "$descendants = @{}",
    "while ($pending.Count -gt 0) {",
    "  $parentProcessId = [int]$pending.Dequeue()",
    "  if ($visitedParents.ContainsKey($parentProcessId)) { continue }",
    "  $visitedParents[$parentProcessId] = $true",
    "  $parentCreation = if ($byPid.ContainsKey($parentProcessId)) { $byPid[$parentProcessId].CreationDate } else { [DateTime]::Parse($rootCreation).ToUniversalTime() }",
    "  foreach ($processInfo in $processes | Where-Object { $_.ParentProcessId -eq $parentProcessId -and $_.CreationDate -ge $parentCreation }) {",
    "    $processId = [int]$processInfo.ProcessId",
    `    $identityKey = "$processId|$($processInfo.CreationDate.ToUniversalTime().ToString('o'))"`,
    "    if (-not $descendants.ContainsKey($identityKey)) {",
    "      $descendants[$identityKey] = [pscustomobject]@{ pid = $processId; creationDate = $processInfo.CreationDate.ToUniversalTime().ToString('o') }",
    "    }",
    "    $pending.Enqueue($processId)",
    "  }",
    "}",
    '$tracked = @($known) + @($descendants.Values) | Group-Object { "$($_.pid)|$($_.creationDate)" } | ForEach-Object { $_.Group[0] }',
    'foreach ($identity in $descendants.Values) { Write-Output "D|$($identity.pid)|$($identity.creationDate)" }',
    "foreach ($identity in $tracked) {",
    "  $currentProcess = $byPid[[int]$identity.pid]",
    `  if ($null -ne $currentProcess -and $currentProcess.CreationDate.ToUniversalTime().ToString('o') -eq [string]$identity.creationDate) { Write-Output "A|$($identity.pid)|$($identity.creationDate)" }`,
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
    "  $matchingProcess = $processes | Where-Object { $_.ProcessId -eq [int]$identity.pid -and $_.CreationDate.ToUniversalTime().ToString('o') -eq [string]$identity.creationDate } | Select-Object -First 1",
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

export async function startupFailure(
  message: string,
  resources: LaunchResources,
): Promise<Error> {
  const [stdoutTail, stderrTail] = await Promise.all([
    tailLog(resources.stdoutLogPath),
    tailLog(resources.stderrLogPath),
  ]);
  return new Error(
    `${message}\nReadiness observation: ${JSON.stringify(resources.readinessObservation ?? "unavailable")}\nStartup logs:\n` +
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

  await launch.endpoints?.release();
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
  await resources.endpoints?.release();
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
  probeReadiness: () => Promise<boolean> = () => isCdpReady(launch),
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

export async function nativeListenersReady(
  launch: TauriLaunch,
  query = runPowerShell,
  phase: "frontend" | "all" = "all",
): Promise<boolean> {
  if (!launch.endpoints) throw new Error("Missing allocated native endpoints");
  const ports =
    phase === "frontend"
      ? [launch.endpoints.frontendPort, launch.endpoints.hmrPort]
      : [
          launch.endpoints.frontendPort,
          launch.endpoints.cdpPort,
          launch.endpoints.hmrPort,
        ];
  const root = requireOwnedNativeRoot(launch);
  const observation = observeReadiness(launch);
  observation.listeners = unknownListeners(launch);
  observation.listenerQuery = "unknown";
  observation.webviews = {
    state: "unknown",
    records: [],
    truncated: false,
    listenerPortCoverage: "selected-only",
  };
  const script = [
    `$ports = @(${ports.join(",")})`,
    `$root = ${root.pid}`,
    `$expectedCreation = '${root.creationDate.replaceAll("'", "''")}'`,
    "$listenerQueryErrors = @()",
    "$listeners = @(Get-NetTCPConnection -LocalPort $ports -State Listen -ErrorAction SilentlyContinue -ErrorVariable listenerQueryErrors)",
    `$expectedProfile = '${launch.profileDir.replaceAll("'", "''")}'`,
    "$listenerObservation = [DateTime]::UtcNow",
    "$processes = @(Get-CimInstance Win32_Process -ErrorAction Stop)",
    "$byPid = @{}",
    "foreach ($p in $processes) { $byPid[[int]$p.ProcessId] = $p }",
    "if (-not $byPid.ContainsKey($root)) { throw 'root process was not available for listener snapshot' }",
    "if ($byPid[$root].CreationDate.ToUniversalTime().ToString('o') -ne $expectedCreation) { throw 'root process identity changed before snapshot' }",
    "$owned = @{}; $pending = New-Object System.Collections.Queue; $pending.Enqueue($root)",
    "while ($pending.Count -gt 0) {",
    "  $id = [int]$pending.Dequeue(); if ($owned.ContainsKey($id)) { continue }; $owned[$id] = $true",
    "  foreach ($p in $processes) { if ([int]$p.ParentProcessId -eq $id -and $p.CreationDate -ge $byPid[$id].CreationDate) { $pending.Enqueue([int]$p.ProcessId) } }",
    "}",
    "$rows = New-Object 'System.Collections.Generic.List[string]'",
    `foreach ($id in $owned.Keys) { $rows.Add("PROCESS|$id|$($byPid[$id].CreationDate.ToUniversalTime().ToString('o'))") }`,
    "foreach ($listener in $listeners) {",
    "  $p = $byPid[[int]$listener.OwningProcess]",
    `  if ($null -eq $p) { $rows.Add("PENDING|$($listener.LocalPort)|$($listener.OwningProcess)|unavailable"); continue }`,
    "  $creation = $p.CreationDate.ToUniversalTime().ToString('o')",
    `  if ($p.CreationDate.ToUniversalTime() -gt $listenerObservation) { $rows.Add("PENDING|$($listener.LocalPort)|$($p.ProcessId)|$creation"); continue }`,
    "  $status = if ($owned.ContainsKey([int]$p.ProcessId)) { 'OWNED' } else { 'FOREIGN' }",
    `  $rows.Add("$status|$($listener.LocalPort)|$($p.ProcessId)|$creation")`,
    "}",
    '$currentRoot = Get-CimInstance Win32_Process -Filter "ProcessId = $root" -ErrorAction Stop',
    "if ($null -eq $currentRoot -or $currentRoot.CreationDate.ToUniversalTime().ToString('o') -ne $expectedCreation) { throw 'root process identity changed before snapshot' }",

    // Diagnostics reuse this same owned process table and selected listener snapshot.
    "$diagBrowsers = @($owned.Keys | Sort-Object | ForEach-Object { $byPid[$_] } | Where-Object { $_.Name -ieq 'msedgewebview2.exe' })",
    "$diagWebviews = @(foreach ($p in @($diagBrowsers | Select-Object -First 8)) {",
    "  $cmd = [string]$p.CommandLine; $available = -not [string]::IsNullOrWhiteSpace($cmd)",
    "  $portMatches = @([regex]::Matches($cmd, '(?:^|\\s)--remote-debugging-port=\"?(\\d{1,5})\"?(?=\\s|$)'))",
    "  $remotePorts = @($portMatches | Select-Object -Last 4 | ForEach-Object { $n = [int]$_.Groups[1].Value; if ($n -gt 0 -and $n -lt 65536) { $n } })",
    '  $typeMatches = @([regex]::Matches($cmd, \'(?:^|\\s)--type=(?:"([^"]*)"|(\\S+))\'))',
    "  $kind = if ($available) { 'browser' } else { 'unknown' }",
    "  if ($typeMatches.Count) { $m = $typeMatches[-1]; $kind = if ($m.Groups[1].Success) { $m.Groups[1].Value } else { $m.Groups[2].Value }; if (@('browser','renderer','gpu-process','utility','crashpad-handler') -notcontains $kind) { $kind = 'other' } }",
    '  $profileMatches = @([regex]::Matches($cmd, \'(?:^|\\s)--user-data-dir=(?:"([^"]*)"|(\\S+))\'))',
    "  $profileMatch = 'unavailable'",
    "  if ($profileMatches.Count) { $m = $profileMatches[-1]; $value = if ($m.Groups[1].Success) { $m.Groups[1].Value } else { $m.Groups[2].Value }; $profileMatch = if ([string]::Equals($value, $expectedProfile, [StringComparison]::OrdinalIgnoreCase)) { 'match' } else { 'mismatch' } }",
    "  [pscustomobject]@{pid=[int]$p.ProcessId;parentPid=[int]$p.ParentProcessId;creationDate=$p.CreationDate.ToUniversalTime().ToString('o');name='msedgewebview2.exe';argumentsAvailable=$available;remotePorts=$remotePorts;remotePortsTruncated=($portMatches.Count -gt 4);processType=$kind;profileMatch=$profileMatch}",
    "})",
    "$complete = @($listenerQueryErrors | Where-Object { $_.FullyQualifiedErrorId -notlike 'CmdletizationQuery_NotFound*' -or $_.CategoryInfo.Category -ne 'ObjectNotFound' }).Count -eq 0",
    "$diagnostic = @{complete=$complete;webviews=$diagWebviews;webviewsTruncated=($diagBrowsers.Count -gt 8)} | ConvertTo-Json -Compress -Depth 4",
    '$rows.Add("DIAGNOSTIC|$diagnostic")',
    "foreach ($row in $rows) { Write-Output $row }",
  ].join("; ");
  let output: string;
  try {
    output = await query(script);
  } catch (error) {
    observation.listenerQuery = "failed";
    throw error;
  }
  const lines = output.trim().split(/\r?\n/).filter(Boolean);
  const processes = new Map<string, ProcessIdentity>();
  for (const line of lines.filter((line) => line.startsWith("PROCESS|"))) {
    const fields = line.split("|");
    const pid = Number(fields[1]);
    const creationDate = fields[2];
    if (
      fields.length !== 3 ||
      !Number.isInteger(pid) ||
      pid <= 0 ||
      !creationDate
    )
      throw new Error(`Malformed native process ownership evidence: ${line}`);
    const identity = { pid, creationDate };
    processes.set(processIdentityKey(identity), identity);
  }
  if (!processes.has(processIdentityKey(root)))
    throw new Error(
      "Native listener snapshot is missing the captured owned root",
    );
  for (const identity of processes.values())
    mergeOwnedProcessIdentity(launch, identity);
  const snapshotComplete = readSnapshotDiagnostics(launch, lines, processes);
  if (snapshotComplete)
    for (const listener of Object.values(observation.listeners))
      if (listener.port !== null && ports.includes(listener.port))
        listener.state = "absent";
  const found = new Set<number>();
  for (const line of lines.filter(
    (line) => !line.startsWith("PROCESS|") && !line.startsWith("DIAGNOSTIC|"),
  )) {
    const fields = line.split("|");
    const [status, portText, pidText, creationDate] = fields;
    const port = Number(portText),
      pid = Number(pidText);
    if (
      fields.length !== 4 ||
      !ports.includes(port) ||
      !Number.isInteger(pid) ||
      pid <= 0 ||
      !creationDate ||
      !["OWNED", "PENDING", "FOREIGN"].includes(status)
    )
      throw new Error(`Malformed native listener ownership evidence: ${line}`);
    const listener = Object.values(observation.listeners).find(
      (listener) => listener.port === port,
    );
    const owner = {
      pid,
      creationDate: utcIdentity(creationDate),
      state: "pending" as "pending" | "owned" | "foreign",
    };
    if (listener) {
      if (listener.owners.length < 4) listener.owners.push(owner);
      else listener.truncated = true;
      if (status === "PENDING" && listener.state !== "owned")
        listener.state = "pending";
    }
    if (status === "PENDING") continue;
    if (
      status === "FOREIGN" ||
      !processes.has(processIdentityKey({ pid, creationDate }))
    ) {
      owner.state = "foreign";
      if (listener) listener.state = "foreign";
      throw new Error(
        `Native endpoint listener is not part of the captured owned application tree: ${line}`,
      );
    }
    owner.state = "owned";
    if (listener) listener.state = "owned";
    found.add(port);
  }
  for (const browser of observation.webviews.records)
    browser.listenerPorts = Object.values(observation.listeners)
      .filter(
        (listener) =>
          listener.state === "owned" &&
          listener.owners.some(
            (owner) =>
              owner.state === "owned" &&
              owner.pid === browser.pid &&
              owner.creationDate === browser.creationDate,
          ),
      )
      .map((listener) => listener.port as number);
  return ports.every((port) => found.has(port));
}

function requireOwnedNativeRoot(launch: TauriLaunch): ProcessIdentity {
  const root = launch.rootProcessIdentity;
  if (
    launch.processTreeSnapshotError ||
    !root ||
    root.pid !== launch.process.pid ||
    !launch.ownedProcesses.has(processIdentityKey(root))
  )
    throw new Error(
      `Native launcher ownership unavailable: ${launch.processTreeSnapshotError ?? "missing root identity"}`,
    );
  return root;
}

export async function grantNativeStartup(
  launch: TauriLaunch,
  cancelled: () => boolean,
): Promise<void> {
  requireOwnedNativeRoot(launch);
  if (!launch.endpoints) throw new Error("Missing native endpoint reservation");
  await launch.endpoints.release([
    launch.endpoints.frontendPort,
    launch.endpoints.hmrPort,
  ]);
  if (cancelled())
    throw new Error("Native startup cancelled before child grant");
  if (!launch.process.send)
    throw new Error("Owned native launcher has no IPC channel");
  await new Promise<void>((resolve, reject) =>
    launch.process.send?.({ type: "start-frontend" }, (error) =>
      error ? reject(error) : resolve(),
    ),
  );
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
  let launch: TauriLaunch | undefined;
  try {
    launch = await lifecycle.start();
    if (!launch || lifecycle.cancelled)
      throw new Error("Native startup cancelled");
    await recordNativePhase(
      launch,
      "root-owned",
      requireOwnedNativeRoot(launch),
    );
    await grantNativeStartup(launch, () => lifecycle.cancelled);
    await recordNativePhase(launch, "launching", launch.rootProcessIdentity);
    if (process.env.KIKI_E2E_INJECT_FAILURE === "startup")
      throw await startupFailure("Intentional native startup failure", launch);
    let applicationStarted = false;
    const startedAt = Date.now();
    while (
      !lifecycle.cancelled &&
      Date.now() - startedAt < STARTUP_TIMEOUT_MS
    ) {
      if (
        !applicationStarted &&
        (await nativeListenersReady(launch, runPowerShell, "frontend"))
      ) {
        await launch.endpoints?.release();
        if (lifecycle.cancelled) break;
        await new Promise<void>((resolve, reject) =>
          launch?.process.send?.({ type: "start-application" }, (error) =>
            error ? reject(error) : resolve(),
          ),
        );
        applicationStarted = true;
        await recordNativePhase(
          launch,
          "application-starting",
          launch.rootProcessIdentity ?? undefined,
        );
      }
      const endpointsReady =
        applicationStarted && (await nativeListenersReady(launch));
      const readiness = await probeOwnedLaunchReadiness(
        launch,
        endpointsReady ? undefined : async () => false,
      );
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
        await recordNativePhase(launch, "ready", launch.rootProcessIdentity);
        if (lifecycle.cancelled) break;
        return;
      }
      await sleep(1000);
    }
    throw await startupFailure(
      lifecycle.cancelled
        ? "Native startup cancelled"
        : `CDP endpoint not ready at ${cdpUrl()} within ${STARTUP_TIMEOUT_MS}ms. Verify Tauri dev startup and CDP availability.`,
      launch,
    );
  } catch (error) {
    // Preserve the startup cause even when strict cleanup also rejects.
    console.error("[e2e] native setup failed before cleanup:", error);
    console.error(
      "[e2e] readiness last observation:",
      JSON.stringify(launch?.readinessObservation ?? "unavailable"),
    );
    await lifecycle.cleanup();
    throw error;
  }
}

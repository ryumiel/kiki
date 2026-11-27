import { type ChildProcess, spawn } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import {
  mkdir,
  mkdtemp,
  open,
  readFile,
  rm,
  writeFile,
} from "node:fs/promises";
import { createServer, type Server } from "node:net";
import { tmpdir } from "node:os";
import { basename, dirname, isAbsolute, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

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
const STARTUP_READINESS_QUERY_TIMEOUT_MS = 10_000;
const TASKKILL_TIMEOUT_MS = 10_000;
const windowsTcpListenersPath = join(
  dirname(fileURLToPath(import.meta.url)),
  "WindowsTcpListeners.cs",
);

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

type QueryRole = "ownership" | "readiness" | "termination" | "confirmation";
type QueryStage =
  | "entry"
  | "listeners"
  | "processes"
  | "tree"
  | "recheck"
  | "format";
type QueryEvent = {
  kind:
    | "invoke"
    | "spawn"
    | "marker"
    | "exit"
    | "close"
    | "timeout"
    | "error"
    | "kill";
  atMs: number;
  stage?: QueryStage;
  boundary?: "begin" | "end";
  scriptMs?: number;
  code?: number | null;
  result?: boolean | "threw";
  pid?: number;
  signal?: string | null;
  error?: DiagnosticError;
};
type QueryObservation = {
  id: number;
  role: QueryRole;
  invokedAtMs: number;
  state: "active" | "completed" | "failed" | "timed-out";
  events: QueryEvent[];
  droppedEvents: number;
};
type DiagnosticError = { errorClass: string; errorCode?: string };
type ProcessEvidenceCut = {
  point: "before-cleanup" | "after-cleanup";
  observedAtMs: number;
  root: {
    pid: number | null;
    creationDate: string;
    exitCode: number | null | "unknown";
    signal: string | null | "unknown";
    error: DiagnosticError | null;
  };
  identities: ProcessIdentity[];
  totalCount: number;
  invalidCount: number;
  truncated: boolean;
  snapshotError: string | null;
  unknown: boolean;
};
type CompletedReadinessSnapshot = Pick<
  NativeReadinessObservation,
  "listenerQuery" | "listeners" | "webviews"
> & {
  phase: "frontend" | "all";
  queryId: number | null;
  // Original helper-close arrival, not a later failure time or OS snapshot time.
  observedAtMs: number | null;
  ready: boolean;
};

type NativeMeasurement = {
  sequence: number;
  queries: Partial<
    Record<QueryRole, { last: QueryObservation; failed?: QueryObservation }>
  >;
  cuts: Partial<Record<ProcessEvidenceCut["point"], ProcessEvidenceCut>>;
  rootKill?: { result: boolean | "threw"; error?: DiagnosticError };
  lastCompletedReadiness?: CompletedReadinessSnapshot;
};
const QUERY_STAGES: readonly QueryStage[] = [
  "entry",
  "listeners",
  "processes",
  "tree",
  "recheck",
  "format",
];
const QUERY_ROLES: readonly QueryRole[] = [
  "ownership",
  "readiness",
  "termination",
  "confirmation",
];
const MAX_EVIDENCE_BYTES = 64 * 1024;

function measurement(launch: TauriLaunch): NativeMeasurement {
  launch.measurement ??= { sequence: 0, queries: {}, cuts: {} };
  return launch.measurement;
}
function diagnosticError(error: unknown): DiagnosticError {
  const result: DiagnosticError = {
    errorClass: probeError(error).errorClass ?? "unknown",
  };
  try {
    const code = (error as { code?: unknown } | null)?.code;
    if (
      typeof code === "string" &&
      [
        "EPERM",
        "EACCES",
        "ESRCH",
        "ENOENT",
        "ENOMEM",
        "EPIPE",
        "EEXIST",
      ].includes(code)
    )
      result.errorCode = code;
  } catch {
    /* Error properties are untrusted observations. */
  }
  return result;
}
function queryStage(stage: QueryStage, boundary: "begin" | "end"): string {
  const commandStatus =
    boundary === "end" && stage !== "entry"
      ? "$kikiQueryCommandStatus = $?; $kikiQueryStatusRecorded = $true; "
      : "";
  return (
    commandStatus +
    "if ($null -ne $kikiQueryTimer) { [Console]::Error.WriteLine('KIKI_QUERY_V1|' + $kikiQueryId + '|" +
    stage +
    "|" +
    boundary +
    "|' + $kikiQueryTimer.ElapsedMilliseconds); [Console]::Error.Flush() }"
  );
}
function snapshotErrorKind(error: string | null): string | null {
  if (!error) return null;
  if (error.includes("timed out")) return "query-timeout";
  if (error.includes("identity changed")) return "identity-changed";
  if (error.includes("root process exited")) return "root-exited";
  if (error.includes("root process") || error.includes("root PID"))
    return "root-unavailable";
  return "other-error";
}
function diagnosticSignal(signal: unknown): string | null {
  if (signal === null) return null;
  if (
    typeof signal === "string" &&
    [
      "SIGTERM",
      "SIGKILL",
      "SIGINT",
      "SIGBREAK",
      "SIGABRT",
      "SIGILL",
      "SIGSEGV",
      "SIGFPE",
      "SIGBUS",
      "SIGHUP",
      "SIGQUIT",
      "SIGPIPE",
    ].includes(signal)
  )
    return signal;
  return "unknown";
}
function captureProcessEvidence(
  launch: TauriLaunch,
  point: ProcessEvidenceCut["point"],
): void {
  try {
    const identities: ProcessIdentity[] = [];
    let invalidCount = 0;
    for (const identity of launch.ownedProcesses.values()) {
      if (
        !Number.isSafeInteger(identity.pid) ||
        identity.pid <= 0 ||
        utcIdentity(identity.creationDate) === "unknown"
      ) {
        invalidCount++;
        continue;
      }
      if (identities.length < 256)
        identities.push({
          pid: identity.pid,
          creationDate: identity.creationDate,
        });
    }
    const exit = launch.process.exitCode;
    const signal = launch.process.signalCode;
    measurement(launch).cuts[point] = {
      point,
      observedAtMs: Math.round(performance.now()),
      root: {
        pid: Number.isSafeInteger(launch.process.pid)
          ? (launch.process.pid ?? null)
          : null,
        creationDate: utcIdentity(
          launch.rootProcessIdentity?.creationDate ?? "",
        ),
        exitCode:
          exit === null || Number.isSafeInteger(exit) ? exit : "unknown",
        signal: diagnosticSignal(signal),
        error: launch.spawnError ? diagnosticError(launch.spawnError) : null,
      },
      identities,
      totalCount: launch.ownedProcesses.size,
      invalidCount,
      truncated: launch.ownedProcesses.size - invalidCount > identities.length,
      snapshotError: snapshotErrorKind(launch.processTreeSnapshotError),
      unknown:
        invalidCount > 0 ||
        diagnosticSignal(signal) === "unknown" ||
        launch.processTreeSnapshotError !== null ||
        identities.length !== launch.ownedProcesses.size ||
        !launch.rootProcessIdentity ||
        launch.rootProcessIdentity.pid !== launch.process.pid ||
        utcIdentity(launch.rootProcessIdentity.creationDate) === "unknown",
    };
  } catch {
    // Diagnostic collection must not replace a startup or shutdown result.
    console.warn("[e2e] process evidence observation unavailable");
  }
}
export function serializeNativeEvidence(launch: TauriLaunch): string {
  const source = measurement(launch);
  const queries = QUERY_ROLES.flatMap((role) => {
    const slot = source.queries[role];
    if (!slot) return [];
    return [
      {
        role,
        last: slot.last,
        failedId: slot.failed?.id ?? null,
        previousFailure: slot.failed !== slot.last ? slot.failed : undefined,
      },
    ];
  });
  // Copy cuts before enforcing the aggregate byte budget; never change ownership.
  const cuts = Object.values(source.cuts).map((cut) => ({
    ...cut,
    identities: [...cut.identities],
  }));
  const lastCompletedReadiness = source.lastCompletedReadiness ?? null;
  const value = {
    format: "kiki-native-process-evidence/v1",
    authority: "observation-only",
    timing: "parent monotonic arrival; script elapsed milliseconds",
    overhead:
      "fixed marker writes and evidence serialization add measurement overhead",
    cleanup: launch.evidenceCleanup ?? "unknown",
    rootKill: source.rootKill ?? null,
    lastCompletedReadiness,
    queries,
    cuts,
    unknown: cuts.length !== 2 || cuts.some((cut) => cut.unknown),
  };
  // Repeated PID/UTC records in the completed observation share the same cap.
  const readinessIdentityCount = lastCompletedReadiness
    ? Object.values(lastCompletedReadiness.listeners).reduce(
        (total, listener) => total + listener.owners.length,
        lastCompletedReadiness.webviews.records.length,
      )
    : 0;
  let identityCount = cuts.reduce(
    (total, cut) => total + cut.identities.length,
    readinessIdentityCount,
  );
  let text = JSON.stringify(value);
  while (
    identityCount > 256 ||
    Buffer.byteLength(text, "utf8") > MAX_EVIDENCE_BYTES
  ) {
    const cut = cuts.find((entry) => entry.identities.length > 0);
    if (!cut)
      throw new Error("Bounded native evidence exceeds its byte budget");
    cut.identities.pop();
    identityCount--;
    cut.truncated = true;
    cut.unknown = true;
    value.unknown = true;
    text = JSON.stringify(value);
  }
  return text;
}
async function writeNativeEvidence(launch: TauriLaunch): Promise<void> {
  if (!launch.evidencePath) return;
  const text = serializeNativeEvidence(launch);
  await writeFile(launch.evidencePath, text, { encoding: "utf8", flag: "wx" });
  const leaf = basename(launch.evidencePath);
  if (/^native-process-evidence-[0-9a-f-]{36}\.json$/.test(leaf)) {
    console.info(
      "[e2e] process evidence retained:",
      leaf,
      "sha256=" + createHash("sha256").update(text).digest("hex"),
      "bytes=" + Buffer.byteLength(text, "utf8"),
    );
  }
}
async function retainNativeEvidence(
  launch: TauriLaunch,
  write: typeof writeNativeEvidence,
): Promise<void> {
  try {
    await write(launch);
  } catch (error) {
    console.warn(
      "[e2e] process evidence write unavailable:",
      JSON.stringify(diagnosticError(error)),
    );
  }
}

type LaunchResources = {
  readinessObservation?: NativeReadinessObservation;
  evidencePath?: string;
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
  measurement?: NativeMeasurement;
  evidenceCleanup?: "completed" | "failed" | "unknown";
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

function startupWaitBudget(
  ceilingMs: number,
  deadline?: number,
  now = performance.now(),
): number {
  if (deadline === undefined) return ceilingMs;
  const remaining = Math.floor(deadline - now);
  if (remaining <= 0)
    throw new Error("Native startup polling deadline expired");
  return Math.min(ceilingMs, remaining);
}

async function isCdpReady(
  launch: TauriLaunch,
  startupDeadline?: number,
): Promise<boolean> {
  const timeoutMs = startupWaitBudget(2000, startupDeadline);
  const observation = observeReadiness(launch);
  const attempts = Math.min(observation.probe.attempts + 1, 1_000_000);
  observation.probe = { attempts, state: "pending" };
  try {
    const response = await fetch(`${cdpUrl()}/json/version`, {
      method: "GET",
      signal: AbortSignal.timeout(timeoutMs),
    });
    observation.probe = {
      attempts,
      state: response.ok ? "ok" : "http-error",
      httpStatus: response.status,
    };
    startupWaitBudget(2000, startupDeadline);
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
      evidencePath: join(
        RESULTS_DIR,
        `native-process-evidence-${randomUUID()}.json`,
      ),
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

function isObject(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

export function nativeTauriConfig(resources: LaunchResources, base: unknown) {
  const endpoints = resources.endpoints;
  if (
    !endpoints ||
    ![endpoints.frontendPort, endpoints.cdpPort, endpoints.hmrPort].every(
      (port) => Number.isInteger(port) && port > 0 && port <= 65535,
    ) ||
    new Set([endpoints.frontendPort, endpoints.cdpPort, endpoints.hmrPort])
      .size !== 3 ||
    endpoints.frontendUrl !== `http://127.0.0.1:${endpoints.frontendPort}` ||
    endpoints.cdpUrl !== `http://127.0.0.1:${endpoints.cdpPort}`
  )
    throw new Error("Invalid allocated native endpoints");
  if (!resources.profileDir || !isAbsolute(resources.profileDir))
    throw new Error("Native qualification profile must be absolute");
  if (
    !isObject(base) ||
    !isObject(base.app) ||
    base.app.appDirectoriesOverride !== undefined ||
    !Array.isArray(base.app.windows) ||
    base.app.windows.length !== 1 ||
    !isObject(base.app.windows[0]) ||
    base.app.windows[0].dataDirectory !== undefined ||
    base.app.windows[0].additionalBrowserArgs !== undefined
  )
    throw new Error("Incompatible native window configuration");
  return {
    build: { devUrl: endpoints.frontendUrl, beforeDevCommand: "" },
    app: {
      windows: [
        {
          ...base.app.windows[0],
          additionalBrowserArgs: `--remote-debugging-port=${endpoints.cdpPort} --disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection`,
        },
      ],
      // This isolates Tauri local-data consumers as well as the default WebView.
      appDirectoriesOverride: { localData: resources.profileDir },
    },
  };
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
      const config = nativeTauriConfig(
        resources,
        JSON.parse(
          await readFile(
            join(repoRoot, "crates/kiki-desktop/tauri.conf.json"),
            "utf8",
          ),
        ),
      );
      const tauriProcess = operations.spawnNative(
        process.execPath,
        [
          resolve(process.cwd(), "e2e/native-launcher.mjs"),
          cliPath,
          JSON.stringify(config),
          join(repoRoot, "desktop/node_modules/vite/bin/vite.js"),
          join(repoRoot, "desktop"),
          join(repoRoot, "target/debug/kiki-desktop.exe"),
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

export async function runPowerShell(
  script: string,
  timeoutMs = PROCESS_QUERY_TIMEOUT_MS,
  context?: {
    launch: TauriLaunch;
    role: QueryRole;
    spawnQuery?: typeof spawn;
    now?: () => number;
    startupDeadline?: number;
  },
): Promise<string> {
  const now = context?.now ?? (() => performance.now());
  const startedAt = now();
  const owner = context ? measurement(context.launch) : undefined;
  const record: QueryObservation | undefined =
    context && owner
      ? {
          id: Math.min(++owner.sequence, 1_000_000),
          role: context.role,
          invokedAtMs: Math.round(startedAt),
          state: "active",
          events: [],
          droppedEvents: 0,
        }
      : undefined;
  if (owner && record)
    owner.queries[record.role] = {
      last: record,
      failed: owner.queries[record.role]?.failed,
    };
  function event(
    kind: QueryEvent["kind"],
    fields: Omit<QueryEvent, "kind" | "atMs"> = {},
  ): void {
    if (!record) return;
    if (record.events.length >= 24) {
      record.droppedEvents++;
      return;
    }
    record.events.push({
      kind,
      atMs: Math.max(0, Math.min(1_000_000, Math.round(now() - startedAt))),
      ...fields,
    });
  }
  function failed(state: "failed" | "timed-out"): void {
    if (!record || !owner) return;
    record.state = state;
    const slot = owner.queries[record.role];
    if (slot) slot.failed = record;
  }
  const instrumented = record
    ? "$kikiQueryId = '" +
      record.id +
      "'; $kikiQueryStatusRecorded = $false; $kikiQueryTimer = [Diagnostics.Stopwatch]::StartNew(); " +
      queryStage("entry", "begin") +
      "; " +
      script +
      "; $kikiQueryFallbackStatus = $?; " +
      queryStage("entry", "end") +
      "; if ($kikiQueryStatusRecorded) { if (-not $kikiQueryCommandStatus) { exit 1 } } elseif (-not $kikiQueryFallbackStatus) { exit 1 }"
    : script;
  event("invoke");
  return new Promise((resolve, reject) => {
    let stdout = "";
    let stderr = "";
    let pendingStderr = "";
    let longStderrLine = false;
    let settled = false;
    let query: ChildProcess;
    function consumeLine(line: string): void {
      if (longStderrLine) {
        stderr += line;
        longStderrLine = !line.endsWith("\n");
        return;
      }
      const match =
        /^KIKI_QUERY_V1\|(\d{1,7})\|([a-z]+)\|(begin|end)\|(\d{1,7})\r?\n?$/.exec(
          line,
        );
      if (
        record &&
        match &&
        match[1] === String(record.id) &&
        QUERY_STAGES.includes(match[2] as QueryStage) &&
        Number(match[4]) <= 1_000_000
      ) {
        event("marker", {
          stage: match[2] as QueryStage,
          boundary: match[3] as "begin" | "end",
          scriptMs: Number(match[4]),
        });
      } else stderr += line;
    }
    function flushStderr(final = false): void {
      let newline = pendingStderr.indexOf("\n");
      while (newline !== -1) {
        consumeLine(pendingStderr.slice(0, newline + 1));
        pendingStderr = pendingStderr.slice(newline + 1);
        newline = pendingStderr.indexOf("\n");
      }
      if (final) {
        consumeLine(pendingStderr);
        pendingStderr = "";
      } else if (pendingStderr.length > 256) {
        stderr += pendingStderr;
        pendingStderr = "";
        longStderrLine = true;
      }
    }
    const settle = (action: () => void): void => {
      if (settled) return;
      settled = true;
      clearTimeout(timeout);
      action();
    };
    try {
      timeoutMs = startupWaitBudget(timeoutMs, context?.startupDeadline, now());
    } catch (error) {
      failed("failed");
      reject(error);
      return;
    }
    const timeout = setTimeout(() => {
      event("timeout");
      try {
        event("kill", { result: query.kill() });
      } catch {
        event("kill", { result: "threw" });
      }
      failed("timed-out");
      settle(() =>
        reject(
          new Error(
            "PowerShell process query timed out after " + timeoutMs + "ms",
          ),
        ),
      );
    }, timeoutMs);
    try {
      query = (context?.spawnQuery ?? spawn)(
        "powershell.exe",
        ["-NoProfile", "-NonInteractive", "-Command", instrumented],
        { stdio: ["ignore", "pipe", "pipe"], windowsHide: true },
      );
    } catch (error) {
      event("error", { error: diagnosticError(error) });
      failed("failed");
      settle(() => reject(error));
      return;
    }
    query.once("spawn", () =>
      event("spawn", {
        pid:
          Number.isSafeInteger(query.pid) && (query.pid ?? 0) > 0
            ? query.pid
            : undefined,
      }),
    );
    query.stdout?.on("data", (chunk: Buffer) => {
      stdout += chunk.toString("utf8");
    });
    query.stderr?.on("data", (chunk: Buffer) => {
      pendingStderr += chunk.toString("utf8");
      flushStderr();
    });
    query.once("error", (error) => {
      event("error", { error: diagnosticError(error) });
      if (!settled) failed("failed");
      settle(() => reject(error));
    });
    query.once("exit", (code, signal) =>
      event("exit", { code, signal: diagnosticSignal(signal) }),
    );
    query.once("close", (code, signal) => {
      event("close", { code, signal: diagnosticSignal(signal) });
      flushStderr(true);
      if (code === 0) {
        if (!settled) {
          try {
            startupWaitBudget(timeoutMs, context?.startupDeadline, now());
          } catch (error) {
            failed("failed");
            settle(() => reject(error));
            return;
          }
        }
        if (!settled && record) record.state = "completed";
        settle(() => resolve(stdout));
        return;
      }
      if (!settled) failed("failed");
      settle(() =>
        reject(
          new Error(stderr.trim() || "PowerShell exited with code " + code),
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
    queryStage("processes", "begin"),
    "$processes = @(Get-CimInstance Win32_Process -ErrorAction Stop)",
    queryStage("processes", "end"),
    queryStage("tree", "begin"),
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
    queryStage("tree", "end"),
  ].join("; ");

  try {
    const output = await queryProcessTree(script, PROCESS_QUERY_TIMEOUT_MS, {
      launch,
      role: "ownership",
    });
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
    queryStage("processes", "begin"),
    "$processes = @(Get-CimInstance Win32_Process -ErrorAction Stop)",
    queryStage("processes", "end"),
    queryStage("tree", "begin"),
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
    queryStage("tree", "end"),
  ].join("; ");

  const output = await queryProcessTree(script, PROCESS_QUERY_TIMEOUT_MS, {
    launch,
    role: "confirmation",
  });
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
    // Windows PowerShell 5.1 returns the decoded array as one pipeline item.
    `$known = ConvertFrom-Json '${knownProcesses}'`,
    queryStage("processes", "begin"),
    "$processes = @(Get-CimInstance Win32_Process -ErrorAction Stop)",
    queryStage("processes", "end"),
    queryStage("tree", "begin"),
    "foreach ($identity in $known) {",
    "  $matchingProcess = $processes | Where-Object { $_.ProcessId -eq [int]$identity.pid -and $_.CreationDate.ToUniversalTime().ToString('o') -eq [string]$identity.creationDate } | Select-Object -First 1",
    "  if ($null -ne $matchingProcess) { Stop-Process -Id ([int]$matchingProcess.ProcessId) -Force -ErrorAction SilentlyContinue }",
    "}",
    queryStage("tree", "end"),
  ].join("; ");

  await queryProcesses(script, PROCESS_QUERY_TIMEOUT_MS, {
    launch,
    role: "termination",
  });
}

function terminateOwnedRoot(launch: TauriLaunch): string | undefined {
  const processToStop = launch.process;
  try {
    const result = processToStop.kill();
    try {
      measurement(launch).rootKill = { result };
    } catch {
      /* Observation only. */
    }
    if (result) {
      return undefined;
    }
    return "owned launcher root had already exited before direct termination";
  } catch (error) {
    try {
      measurement(launch).rootKill = {
        result: "threw",
        error: diagnosticError(error),
      };
    } catch {
      /* Observation only. */
    }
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
  const rootTerminationWarning = terminateOwnedRoot(launch);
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
    const rootTerminationWarning = terminateOwnedRoot(launch);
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
    writeEvidence?: typeof writeNativeEvidence;
  } = { stopProcessTree, removeOwnedProfile },
): Promise<void> {
  captureProcessEvidence(launch, "before-cleanup");
  try {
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
    launch.evidenceCleanup = "completed";
  } catch (error) {
    launch.evidenceCleanup = "failed";
    throw error;
  } finally {
    captureProcessEvidence(launch, "after-cleanup");
    await retainNativeEvidence(
      launch,
      operations.writeEvidence ?? writeNativeEvidence,
    );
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
  startupDeadline?: number,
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
    queryStage("listeners", "begin"),
    "try {",
    `  Add-Type -LiteralPath '${windowsTcpListenersPath.replaceAll("'", "''")}' -ErrorAction Stop`,
    "  $listeners = @([WindowsTcpListeners]::Read($ports))",
    "} catch {",
    // Hosts that restrict Add-Type can still obtain an authoritative snapshot through NetTCPIP.
    "  $listeners = @(Get-NetTCPConnection -LocalPort $ports -State Listen -ErrorAction SilentlyContinue -ErrorVariable listenerQueryErrors)",
    "}",
    queryStage("listeners", "end"),
    `$expectedProfile = '${launch.profileDir.replaceAll("'", "''")}'`,
    "$listenerObservation = [DateTime]::UtcNow",
    queryStage("processes", "begin"),
    "$processes = @(Get-CimInstance Win32_Process -ErrorAction Stop)",
    queryStage("processes", "end"),
    queryStage("tree", "begin"),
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
    queryStage("tree", "end"),
    queryStage("recheck", "begin"),
    '$currentRoot = Get-CimInstance Win32_Process -Filter "ProcessId = $root" -ErrorAction Stop',
    "if ($null -eq $currentRoot -or $currentRoot.CreationDate.ToUniversalTime().ToString('o') -ne $expectedCreation) { throw 'root process identity changed before snapshot' }",

    queryStage("recheck", "end"),
    queryStage("format", "begin"),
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
    "$listenerQueryFailures = @($listenerQueryErrors | Where-Object { $_.FullyQualifiedErrorId -notlike 'CmdletizationQuery_NotFound*' -or $_.CategoryInfo.Category -ne 'ObjectNotFound' })",
    "if ($listenerQueryFailures.Count -gt 0) { throw $listenerQueryFailures[0] }",
    "$diagnostic = @{complete=$true;webviews=$diagWebviews;webviewsTruncated=($diagBrowsers.Count -gt 8)} | ConvertTo-Json -Compress -Depth 4",
    '$rows.Add("DIAGNOSTIC|$diagnostic")',
    "foreach ($row in $rows) { Write-Output $row }",
    queryStage("format", "end"),
  ].join("; ");
  let output: string;
  let completedQuery: QueryObservation | undefined;
  try {
    const timeoutMs = startupWaitBudget(
      startupDeadline === undefined
        ? PROCESS_QUERY_TIMEOUT_MS
        : STARTUP_READINESS_QUERY_TIMEOUT_MS,
      startupDeadline,
    );
    const previousQuery = launch.measurement?.queries.readiness?.last;
    const pendingQuery = query(script, timeoutMs, {
      launch,
      role: "readiness",
      startupDeadline,
    });
    const currentQuery = launch.measurement?.queries.readiness?.last;
    output = await pendingQuery;
    if (currentQuery !== previousQuery && currentQuery?.state === "completed")
      completedQuery = currentQuery;
    startupWaitBudget(timeoutMs, startupDeadline);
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
  const ready = snapshotComplete && ports.every((port) => found.has(port));
  try {
    const closedAtMs = completedQuery?.events.find(
      (event) => event.kind === "close",
    )?.atMs;
    const evidence = measurement(launch);
    evidence.lastCompletedReadiness = undefined;
    evidence.lastCompletedReadiness = {
      phase,
      queryId: completedQuery?.id ?? null,
      observedAtMs:
        completedQuery && closedAtMs !== undefined
          ? completedQuery.invokedAtMs + closedAtMs
          : null,
      ready,
      // Preserve existing bounds, unknowns and quoted-switch ambiguity (K390F6).
      ...structuredClone({
        listenerQuery: observation.listenerQuery,
        listeners: observation.listeners,
        webviews: observation.webviews,
      }),
    };
  } catch {
    console.warn("[e2e] completed readiness observation unavailable");
  }
  return ready;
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
  function requestCancellation() {
    cancelled = true;
  }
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
    requestCancellation,
    cleanup() {
      requestCancellation();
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
  await teardownNativeLifecycle(activeLifecycle, activeSetup);
}

/** The runner and injected regressions use the same startup/cleanup join. */
export async function teardownNativeLifecycle(
  lifecycle: ReturnType<typeof createNativeLifecycle> | undefined,
  setup: Promise<void> | undefined,
) {
  lifecycle?.requestCancellation();
  try {
    // Setup owns its error reporting and catch-driven cleanup. Let its current
    // bounded observer settle before disposing the tree it is inspecting.
    await setup?.catch(() => undefined);
  } finally {
    await lifecycle?.cleanup();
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

export async function runNativeSetup(
  lifecycle: ReturnType<typeof createNativeLifecycle>,
  query = runPowerShell,
  recordPhase = recordNativePhase,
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
    await recordPhase(launch, "root-owned", requireOwnedNativeRoot(launch));
    await grantNativeStartup(launch, () => lifecycle.cancelled);
    await recordPhase(launch, "launching", launch.rootProcessIdentity);
    if (process.env.KIKI_E2E_INJECT_FAILURE === "startup")
      throw await startupFailure("Intentional native startup failure", launch);
    let applicationStarted = false;
    // This bounds polling, not initial launch, IPC/file writes, or joined cleanup.
    const startupDeadline = performance.now() + STARTUP_TIMEOUT_MS;
    const canPoll = () =>
      !lifecycle.cancelled && performance.now() < startupDeadline;
    while (canPoll()) {
      if (
        !applicationStarted &&
        (await nativeListenersReady(launch, query, "frontend", startupDeadline))
      ) {
        if (!canPoll()) break;
        await launch.endpoints?.release();
        if (!canPoll()) break;
        await new Promise<void>((resolve, reject) =>
          launch?.process.send?.({ type: "start-application" }, (error) =>
            error ? reject(error) : resolve(),
          ),
        );
        if (!canPoll()) break;
        applicationStarted = true;
        await recordPhase(
          launch,
          "application-starting",
          launch.rootProcessIdentity ?? undefined,
        );
      }
      if (!canPoll()) break;
      const endpointsReady =
        applicationStarted &&
        (await nativeListenersReady(launch, query, "all", startupDeadline));
      if (!canPoll()) break;
      const readiness = await probeOwnedLaunchReadiness(
        launch,
        endpointsReady
          ? () => isCdpReady(launch, startupDeadline)
          : async () => false,
      );
      if (!canPoll()) break;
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
        await recordPhase(launch, "ready", launch.rootProcessIdentity);
        if (!canPoll()) break;
        return;
      }
      if (!canPoll()) break;
      await sleep(startupWaitBudget(1000, startupDeadline));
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

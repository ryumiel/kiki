import {
  type ChildProcess,
  execFileSync,
  type SpawnOptions,
  spawn,
} from "node:child_process";
import { EventEmitter, once } from "node:events";
import {
  mkdir,
  mkdtemp,
  readFile,
  rm,
  stat,
  writeFile,
} from "node:fs/promises";
import { createRequire } from "node:module";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  cleanupLaunch,
  createNativeLifecycle,
  createOwnedDataDirectory,
  grantNativeStartup,
  nativeListenersReady,
  nativeTauriConfig,
  probeOwnedLaunchReadiness,
  requireAvailablePort,
  reserveNativeEndpoints,
  runNativeSetup,
  runPowerShell,
  serializeNativeEvidence,
  snapshotOwnedProcessTree,
  startTauriDev,
  startupFailure,
  stopProcessTree,
  type TauriLaunch,
  teardownNativeLifecycle,
  terminateValidatedTrackedProcesses,
} from "./global-setup";

function fakeLaunch(processOverrides: Partial<ChildProcess> = {}): TauriLaunch {
  return {
    profileDir: "C:\\temp\\owned-e2e-profile",
    endpoints: {
      frontendPort: 31000,
      cdpPort: 31001,
      hmrPort: 31002,
      frontendUrl: "http://127.0.0.1:31000",
      cdpUrl: "http://127.0.0.1:31001",
      release: async () => undefined,
    },
    stdoutLogPath: "stdout.log",
    stderrLogPath: "stderr.log",
    process: {
      pid: 4242,
      exitCode: null,
      kill: vi.fn(() => true),
      ...processOverrides,
    } as unknown as ChildProcess,
    spawnError: null,
    ownedProcesses: new Map(),
    rootProcessIdentity: null,
    processTreeSnapshotError: null,
  };
}

function syntheticListenerQuery(
  launch: TauriLaunch,
  id = "CmdletizationQuery_NotFound_LocalPort",
  category = "ObjectNotFound",
  missing: number[] = [],
): typeof runPowerShell {
  const root = launch.rootProcessIdentity;
  if (!root) throw new Error("fixture root unavailable");
  const fixture = `
$fixtureRoot = [pscustomobject]@{ProcessId=${root.pid};ParentProcessId=1;CreationDate=[DateTime]::Parse('${root.creationDate}');Name='node.exe'}
function Add-Type { throw 'Exercise the NetTCPIP fallback' }
function Get-CimInstance { param($ClassName,$Filter,$ErrorAction) $fixtureRoot }
function Get-NetTCPConnection {
 param($LocalPort,$State,$ErrorAction,$ErrorVariable)
 Set-Variable -Scope 1 -Name $ErrorVariable -Value @([pscustomobject]@{FullyQualifiedErrorId='${id}';CategoryInfo=[pscustomobject]@{Category='${category}'}})
 foreach($p in $LocalPort){if(@(${missing.join(",")}) -notcontains $p){[pscustomobject]@{LocalPort=$p;OwningProcess=${root.pid}}}}
}
`;
  return (script, timeout, context) =>
    runPowerShell(fixture + script, timeout, context);
}

async function startSleepingProcess(): Promise<ChildProcess> {
  const child = spawn(
    "powershell.exe",
    ["-NoProfile", "-NonInteractive", "-Command", "Start-Sleep -Seconds 60"],
    { stdio: "ignore", windowsHide: true },
  );
  await new Promise<void>((resolve, reject) => {
    child.once("spawn", resolve);
    child.once("error", reject);
  });
  return child;
}

function getCreationDate(pid: number): string {
  return execFileSync(
    "powershell.exe",
    [
      "-NoProfile",
      "-NonInteractive",
      "-Command",
      `$processInfo = Get-CimInstance Win32_Process -Filter 'ProcessId = ${pid}' -ErrorAction Stop; if ($null -eq $processInfo) { throw 'process not found' }; [Console]::Out.Write($processInfo.CreationDate.ToUniversalTime().ToString('o'))`,
    ],
    { encoding: "utf8", windowsHide: true },
  ).trim();
}

async function waitForExit(child: ChildProcess): Promise<void> {
  if (child.exitCode !== null) {
    return;
  }
  await new Promise<void>((resolve, reject) => {
    const timeout = setTimeout(
      () => reject(new Error(`PID ${child.pid} did not exit`)),
      5_000,
    );
    child.once("exit", () => {
      clearTimeout(timeout);
      resolve();
    });
  });
}

describe("owned E2E process cleanup", () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("terminates the owned root but retains the profile when snapshotting fails", async () => {
    const launch = fakeLaunch();
    launch.ownedProcesses.set("4343|created", {
      pid: 4343,
      creationDate: "created",
    });
    const snapshot = vi.fn(async () => {
      launch.processTreeSnapshotError = "CIM unavailable";
    });
    const terminateValidatedTrackedProcesses = vi.fn(async () => {
      throw new Error("captured cleanup failure");
    });

    const result = await stopProcessTree(launch, {
      platform: "win32",
      snapshotOwnedProcessTree: snapshot,
      terminateValidatedTrackedProcesses,
    });

    expect(result.stopped).toBe(false);
    expect(launch.process.kill).toHaveBeenCalledOnce();
    expect(terminateValidatedTrackedProcesses).toHaveBeenCalledWith(launch);
    expect(result.warning).toContain("directly terminated");
    expect(result.warning).toContain("captured cleanup failure");
  });

  it("attempts captured cleanup even when direct root termination fails", async () => {
    const launch = fakeLaunch({
      kill: vi.fn(() => {
        throw new Error("root handle failure");
      }),
    });
    launch.ownedProcesses.set("4343|created", {
      pid: 4343,
      creationDate: "created",
    });
    const terminateValidatedTrackedProcesses = vi.fn(async () => undefined);

    const result = await stopProcessTree(launch, {
      platform: "win32",
      snapshotOwnedProcessTree: vi.fn(async () => {
        launch.processTreeSnapshotError = "CIM unavailable";
      }),
      terminateValidatedTrackedProcesses,
    });

    expect(terminateValidatedTrackedProcesses).toHaveBeenCalledWith(launch);
    expect(result.stopped).toBe(false);
    expect(result.warning).toContain("root handle failure");
    expect(result.warning).toContain("exact-identity termination");
  });

  it("terminates captured identities and confirms quiescence after the root exits", async () => {
    const launch = fakeLaunch({ exitCode: 0 });
    launch.ownedProcesses.set("4343|created", {
      pid: 4343,
      creationDate: "created",
    });
    const terminateValidatedTrackedProcesses = vi.fn(async () => undefined);
    const waitForTrackedProcessTreeToQuiesce = vi.fn(async () => true);

    const result = await stopProcessTree(launch, {
      platform: "win32",
      terminateValidatedTrackedProcesses,
      waitForTrackedProcessTreeToQuiesce,
    });

    expect(terminateValidatedTrackedProcesses).toHaveBeenCalledWith(launch);
    expect(waitForTrackedProcessTreeToQuiesce).toHaveBeenCalledWith(
      launch,
      4242,
    );
    expect(result).toEqual({ stopped: true });
  });

  it("retains the profile when an exited root has uncertain tree membership", async () => {
    const launch = fakeLaunch({ exitCode: 0 });
    launch.ownedProcesses.set("4343|created", {
      pid: 4343,
      creationDate: "created",
    });
    launch.processTreeSnapshotError = "earlier snapshot failed";
    const terminateValidatedTrackedProcesses = vi.fn(async () => undefined);

    const result = await stopProcessTree(launch, {
      platform: "win32",
      terminateValidatedTrackedProcesses,
      waitForTrackedProcessTreeToQuiesce: vi.fn(async () => false),
    });

    expect(terminateValidatedTrackedProcesses).toHaveBeenCalledOnce();
    expect(result.stopped).toBe(false);
    expect(result.warning).toContain("tree confirmation was unavailable");
  });

  it("clears the taskkill timeout before waiting for process-tree quiescence", async () => {
    vi.useFakeTimers();
    const launch = fakeLaunch();
    launch.ownedProcesses.set("4242|created", {
      pid: 4242,
      creationDate: "created",
    });
    const killer = new EventEmitter() as ChildProcess;
    killer.kill = vi.fn(() => true);
    let finishQuiescence!: (stopped: boolean) => void;
    const quiescence = new Promise<boolean>((resolve) => {
      finishQuiescence = resolve;
    });

    const stopping = stopProcessTree(launch, {
      platform: "win32",
      snapshotOwnedProcessTree: vi.fn(async () => undefined),
      spawnTaskkill: vi.fn(
        () => killer,
      ) as unknown as typeof import("node:child_process").spawn,
      waitForTrackedProcessTreeToQuiesce: vi.fn(() => quiescence),
    });
    await vi.advanceTimersByTimeAsync(0);
    killer.emit("exit", 0);
    await vi.advanceTimersByTimeAsync(10_001);

    expect(killer.kill).not.toHaveBeenCalled();
    finishQuiescence(true);
    await expect(stopping).resolves.toEqual({ stopped: true });
  });

  it("kills a timed-out taskkill helper and uses both owned fallbacks", async () => {
    vi.useFakeTimers();
    const launch = fakeLaunch();
    launch.rootProcessIdentity = { pid: 4242, creationDate: "root-created" };
    launch.ownedProcesses.set("4242|root-created", {
      pid: 4242,
      creationDate: "root-created",
    });
    const killer = new EventEmitter() as ChildProcess;
    killer.kill = vi.fn(() => true);
    const terminateValidatedTrackedProcesses = vi.fn(async () => undefined);

    const stopping = stopProcessTree(launch, {
      platform: "win32",
      snapshotOwnedProcessTree: vi.fn(async () => undefined),
      spawnTaskkill: vi.fn(
        () => killer,
      ) as unknown as typeof import("node:child_process").spawn,
      terminateValidatedTrackedProcesses,
    });
    await vi.advanceTimersByTimeAsync(10_000);
    const result = await stopping;

    expect(killer.kill).toHaveBeenCalledOnce();
    expect(launch.process.kill).toHaveBeenCalledOnce();
    expect(terminateValidatedTrackedProcesses).toHaveBeenCalledWith(launch);
    expect(result.stopped).toBe(false);
    expect(result.warning).toContain("taskkill timed out");
    expect(result.warning).toContain("directly terminated");
    expect(result.warning).toContain("exact-identity termination");
  });

  it("uses both owned fallbacks when taskkill cannot be spawned", async () => {
    const launch = fakeLaunch();
    launch.rootProcessIdentity = { pid: 4242, creationDate: "root-created" };
    launch.ownedProcesses.set("4242|root-created", {
      pid: 4242,
      creationDate: "root-created",
    });
    const terminateValidatedTrackedProcesses = vi.fn(async () => undefined);

    const result = await stopProcessTree(launch, {
      platform: "win32",
      snapshotOwnedProcessTree: vi.fn(async () => undefined),
      spawnTaskkill: vi.fn(() => {
        throw new Error("spawn failed");
      }),
      terminateValidatedTrackedProcesses,
    });

    expect(launch.process.kill).toHaveBeenCalledOnce();
    expect(terminateValidatedTrackedProcesses).toHaveBeenCalledWith(launch);
    expect(result.stopped).toBe(false);
    expect(result.warning).toContain("taskkill could not start");
    expect(result.warning).toContain("directly terminated");
    expect(result.warning).toContain("exact-identity termination");
  });

  it("uses both owned fallbacks after an asynchronous taskkill error", async () => {
    const launch = fakeLaunch();
    launch.rootProcessIdentity = { pid: 4242, creationDate: "root-created" };
    launch.ownedProcesses.set("4242|root-created", {
      pid: 4242,
      creationDate: "root-created",
    });
    const terminateValidatedTrackedProcesses = vi.fn(async () => undefined);
    const killer = new EventEmitter() as ChildProcess;
    killer.kill = vi.fn(() => true);

    const stopping = stopProcessTree(launch, {
      platform: "win32",
      snapshotOwnedProcessTree: vi.fn(async () => undefined),
      spawnTaskkill: vi.fn(
        () => killer,
      ) as unknown as typeof import("node:child_process").spawn,
      terminateValidatedTrackedProcesses,
    });
    await Promise.resolve();
    killer.emit("error", new Error("async taskkill failure"));
    const result = await stopping;

    expect(launch.process.kill).toHaveBeenCalledOnce();
    expect(terminateValidatedTrackedProcesses).toHaveBeenCalledWith(launch);
    expect(result.stopped).toBe(false);
    expect(result.warning).toContain("taskkill failed");
    expect(result.warning).toContain("async taskkill failure");
    expect(result.warning).toContain("exact-identity termination");
  });

  it("uses both owned fallbacks after taskkill exits unsuccessfully", async () => {
    const launch = fakeLaunch();
    launch.rootProcessIdentity = { pid: 4242, creationDate: "root-created" };
    launch.ownedProcesses.set("4242|root-created", {
      pid: 4242,
      creationDate: "root-created",
    });
    const terminateValidatedTrackedProcesses = vi.fn(async () => undefined);
    const killer = new EventEmitter() as ChildProcess;
    killer.kill = vi.fn(() => true);

    const stopping = stopProcessTree(launch, {
      platform: "win32",
      snapshotOwnedProcessTree: vi.fn(async () => undefined),
      spawnTaskkill: vi.fn(
        () => killer,
      ) as unknown as typeof import("node:child_process").spawn,
      terminateValidatedTrackedProcesses,
    });
    await Promise.resolve();
    killer.emit("exit", 23);
    const result = await stopping;

    expect(killer.kill).not.toHaveBeenCalled();
    expect(launch.process.kill).toHaveBeenCalledOnce();
    expect(terminateValidatedTrackedProcesses).toHaveBeenCalledWith(launch);
    expect(result.stopped).toBe(false);
    expect(result.warning).toContain("taskkill exited with code 23");
    expect(result.warning).toContain("tracked owned processes");
    expect(result.warning).toContain("directly terminated");
    expect(result.warning).toContain("exact-identity termination");
  });

  it("discards a later snapshot when the root creation time changes", async () => {
    const launch = fakeLaunch();
    launch.rootProcessIdentity = { pid: 4242, creationDate: "original-root" };
    launch.ownedProcesses.set("4242|original-root", {
      pid: 4242,
      creationDate: "original-root",
    });

    await snapshotOwnedProcessTree(
      launch,
      vi.fn(async () => "4242|replacement-root\n4343|replacement-child"),
      "win32",
    );

    expect(launch.processTreeSnapshotError).toContain(
      "root process identity changed",
    );
    expect(launch.ownedProcesses.has("4343|replacement-child")).toBe(false);
    const terminateValidatedTrackedProcesses = vi.fn(
      async (trackedLaunch: TauriLaunch) => {
        expect(trackedLaunch.ownedProcesses.has("4343|replacement-child")).toBe(
          false,
        );
      },
    );
    const stopResult = await stopProcessTree(launch, {
      platform: "win32",
      snapshotOwnedProcessTree: vi.fn(async () => undefined),
      terminateValidatedTrackedProcesses,
    });
    expect(terminateValidatedTrackedProcesses).toHaveBeenCalledOnce();
    expect(stopResult.stopped).toBe(false);
  });

  it("accepts a matching root snapshot only while the owned root stays alive", async () => {
    const initialLaunch = fakeLaunch();
    await snapshotOwnedProcessTree(
      initialLaunch,
      vi.fn(async () => "4242|initial-root\n4342|initial-child"),
      "win32",
    );
    expect(initialLaunch.rootProcessIdentity).toEqual({
      pid: 4242,
      creationDate: "initial-root",
    });
    expect(initialLaunch.ownedProcesses.has("4342|initial-child")).toBe(true);

    const launch = fakeLaunch();
    launch.rootProcessIdentity = { pid: 4242, creationDate: "original-root" };
    launch.ownedProcesses.set("4242|original-root", {
      pid: 4242,
      creationDate: "original-root",
    });

    await snapshotOwnedProcessTree(
      launch,
      vi.fn(async () => "4242|original-root\n4343|owned-child"),
      "win32",
    );
    expect(launch.ownedProcesses.has("4343|owned-child")).toBe(true);

    const exitedLaunch = fakeLaunch();
    await snapshotOwnedProcessTree(
      exitedLaunch,
      vi.fn(async () => {
        Object.assign(exitedLaunch.process, { exitCode: 0 });
        return "4242|root-created\n4444|unaccepted-child";
      }),
      "win32",
    );
    expect(exitedLaunch.ownedProcesses.size).toBe(0);
    expect(exitedLaunch.processTreeSnapshotError).toContain("exited during");
  });

  it("accepts readiness only while the owned launch remains healthy", async () => {
    const healthyLaunch = fakeLaunch();
    await expect(
      probeOwnedLaunchReadiness(
        healthyLaunch,
        vi.fn(async () => true),
      ),
    ).resolves.toEqual({ ready: true, spawnError: null, exitCode: null });

    const alreadyFailedLaunch = fakeLaunch();
    alreadyFailedLaunch.spawnError = new Error("already failed");
    const skippedProbe = vi.fn(async () => true);
    const alreadyFailedReadiness = await probeOwnedLaunchReadiness(
      alreadyFailedLaunch,
      skippedProbe,
    );
    expect(skippedProbe).not.toHaveBeenCalled();
    expect(alreadyFailedReadiness.ready).toBe(false);
    expect(alreadyFailedReadiness.spawnError).toBe(
      alreadyFailedLaunch.spawnError,
    );

    const spawnFailedLaunch = fakeLaunch();
    const spawnFailure = new Error("spawn failed during probe");
    const spawnFailedReadiness = await probeOwnedLaunchReadiness(
      spawnFailedLaunch,
      vi.fn(async () => {
        spawnFailedLaunch.spawnError = spawnFailure;
        return true;
      }),
    );
    expect(spawnFailedReadiness).toEqual({
      ready: false,
      spawnError: spawnFailure,
      exitCode: null,
    });

    const exitedLaunch = fakeLaunch();
    const exitedReadiness = await probeOwnedLaunchReadiness(
      exitedLaunch,
      vi.fn(async () => {
        Object.assign(exitedLaunch.process, { exitCode: 17 });
        return true;
      }),
    );
    expect(exitedReadiness).toEqual({
      ready: false,
      spawnError: null,
      exitCode: 17,
    });
  });

  it("removes a profile only after process-tree shutdown is confirmed", async () => {
    const launch = fakeLaunch();
    const removeOwnedProfile = vi.fn(async () => undefined);

    await expect(
      cleanupLaunch(launch, {
        stopProcessTree: vi.fn(async () => ({ stopped: false })),
        removeOwnedProfile,
      }),
    ).rejects.toThrow("process tree was not confirmed stopped");
    expect(removeOwnedProfile).not.toHaveBeenCalled();

    await cleanupLaunch(launch, {
      stopProcessTree: vi.fn(async () => ({ stopped: true })),
      removeOwnedProfile,
    });
    expect(removeOwnedProfile).toHaveBeenCalledWith(launch.profileDir);
  });

  it.runIf(process.platform === "win32")(
    "terminates only exact PID and creation-time identities",
    async () => {
      const exactProcess = await startSleepingProcess();
      const mismatchedProcess = await startSleepingProcess();
      try {
        const exactPid = exactProcess.pid;
        const mismatchedPid = mismatchedProcess.pid;
        if (exactPid === undefined || mismatchedPid === undefined) {
          throw new Error("spawned cleanup fixture did not report a PID");
        }

        const exactCreationDate = getCreationDate(exactPid);
        const exactLaunch = fakeLaunch({ exitCode: 0 });
        exactLaunch.ownedProcesses.set(`${exactPid}|${exactCreationDate}`, {
          pid: exactPid,
          creationDate: exactCreationDate,
        });
        await terminateValidatedTrackedProcesses(exactLaunch);
        await waitForExit(exactProcess);

        const mismatchedLaunch = fakeLaunch({ exitCode: 0 });
        mismatchedLaunch.ownedProcesses.set(
          `${mismatchedPid}|mismatched-creation-date`,
          {
            pid: mismatchedPid,
            creationDate: "mismatched-creation-date",
          },
        );
        await terminateValidatedTrackedProcesses(mismatchedLaunch);
        await new Promise((resolve) => setTimeout(resolve, 100));
        expect(mismatchedProcess.exitCode).toBeNull();
      } finally {
        if (exactProcess.exitCode === null) {
          exactProcess.kill();
        }
        if (mismatchedProcess.exitCode === null) {
          mismatchedProcess.kill();
        }
      }
    },
    15_000,
  );

  it.runIf(process.platform === "win32")(
    "passes the PowerShell launcher cleanup regression suite",
    () => {
      const repoRoot = resolve(
        dirname(fileURLToPath(import.meta.url)),
        "../..",
      );
      execFileSync(
        "powershell.exe",
        [
          "-NoProfile",
          "-NonInteractive",
          "-File",
          "scripts/run-e2e-launcher.cleanup.test.ps1",
        ],
        { cwd: repoRoot, stdio: "pipe" },
      );
    },
  );
});

describe("owned native data directory", () => {
  let fixtureRoot: string;
  beforeEach(async () => {
    fixtureRoot = await mkdtemp(join(tmpdir(), "kiki-e2e-data-test-"));
  });
  afterEach(async () => {
    vi.unstubAllEnvs();
    expect(dirname(fixtureRoot)).toBe(resolve(tmpdir()));
    await rm(fixtureRoot, { recursive: true, force: true });
  });

  it.each([
    undefined,
    "",
    "  ",
  ])("keeps the default directory for an absent or blank override (%s)", async (customDataDir) => {
    const dataDir = join(fixtureRoot, ".kiki-dev");
    expect(await createOwnedDataDirectory(dataDir, customDataDir)).toBe(
      dataDir,
    );
    expect((await stat(dataDir)).isDirectory()).toBe(true);
  });

  it("rejects a relative custom directory before creating data", async () => {
    const defaultDataDir = join(fixtureRoot, ".kiki-dev");
    await expect(
      createOwnedDataDirectory(defaultDataDir, "relative-data"),
    ).rejects.toThrow("absolute");
    await expect(stat(defaultDataDir)).rejects.toMatchObject({
      code: "ENOENT",
    });
  });

  it("owns only fresh custom data and retains it on uncertain shutdown", async () => {
    const defaultDataDir = join(fixtureRoot, ".kiki-dev");
    await mkdir(defaultDataDir);
    const sentinel = join(defaultDataDir, "unrelated-data");
    await writeFile(sentinel, "preserve");
    const customDataDir = join(fixtureRoot, "custom data");
    const dataDir = await createOwnedDataDirectory(
      defaultDataDir,
      customDataDir,
    );
    expect(dataDir).toBe(customDataDir);
    const profileDir = await mkdtemp(join(fixtureRoot, "owned-profile-"));
    const launch = { ...fakeLaunch(), dataDir, profileDir };
    const remove = vi.fn(async (target: string) => {
      expect([dataDir, profileDir]).toContain(target);
      await rm(target, { recursive: true, force: true });
    });
    await expect(
      cleanupLaunch(launch, {
        stopProcessTree: async () => ({ stopped: false }),
        removeOwnedProfile: remove,
      }),
    ).rejects.toThrow("cleanup failed");
    expect(remove).not.toHaveBeenCalled();
    expect((await stat(dataDir)).isDirectory()).toBe(true);
    expect((await stat(profileDir)).isDirectory()).toBe(true);
    await cleanupLaunch(launch, {
      stopProcessTree: async () => ({ stopped: true }),
      removeOwnedProfile: remove,
    });
    await expect(stat(dataDir)).rejects.toMatchObject({ code: "ENOENT" });
    await expect(stat(profileDir)).rejects.toMatchObject({ code: "ENOENT" });
    expect(await readFile(sentinel, "utf8")).toBe("preserve");
  });

  it("refuses existing custom data without adopting or deleting it", async () => {
    const defaultDataDir = join(fixtureRoot, ".kiki-dev");
    const customDataDir = join(fixtureRoot, "existing-custom");
    await mkdir(customDataDir);
    const sentinel = join(customDataDir, "unrelated-data");
    await writeFile(sentinel, "preserve");
    await expect(
      createOwnedDataDirectory(defaultDataDir, customDataDir),
    ).rejects.toMatchObject({ code: "EEXIST" });
    expect(await readFile(sentinel, "utf8")).toBe("preserve");
    await expect(stat(defaultDataDir)).rejects.toMatchObject({
      code: "ENOENT",
    });
  });

  it("still refuses existing default data without an override", async () => {
    const defaultDataDir = join(fixtureRoot, ".kiki-dev");
    await mkdir(defaultDataDir);
    const sentinel = join(defaultDataDir, "unrelated-data");
    await writeFile(sentinel, "preserve");
    await expect(
      createOwnedDataDirectory(defaultDataDir),
    ).rejects.toMatchObject({
      code: "EEXIST",
    });
    expect(await readFile(sentinel, "utf8")).toBe("preserve");
  });

  it("forwards the owned directory instead of an ambient app-data setting", async () => {
    vi.stubEnv("KIKI_DATA_DIR", join(fixtureRoot, "unrelated-ambient-data"));
    const dataDir = join(fixtureRoot, "owned data");
    await mkdir(dataDir);
    const resources = {
      ...fakeLaunch(),
      profileDir: await mkdtemp(join(fixtureRoot, "owned-profile-")),
      dataDir,
      stdoutLogPath: join(fixtureRoot, "stdout.log"),
      stderrLogPath: join(fixtureRoot, "stderr.log"),
    };
    const child = Object.assign(new EventEmitter(), {
      pid: 4242,
      exitCode: null,
    }) as ChildProcess;
    const spawnNative = vi.fn(
      (_command: string, _args: string[], _options: SpawnOptions) => child,
    );
    const launch = await startTauriDev(resources, {
      spawnNative: spawnNative as unknown as typeof spawn,
      snapshotOwnedProcessTree: async () => undefined,
    });
    expect(spawnNative).toHaveBeenCalledOnce();
    expect(spawnNative.mock.calls[0][2].env).toMatchObject({
      KIKI_DATA_DIR: dataDir,
      KIKI_DEV: "1",
    });
    const config = JSON.parse(spawnNative.mock.calls[0][1][2]);
    expect(config.app.appDirectoriesOverride).toEqual({
      localData: resources.profileDir,
    });
    expect(config.app.windows).toEqual([
      {
        title: "Kiki",
        width: 800,
        height: 600,
        visible: false,
        additionalBrowserArgs:
          "--remote-debugging-port=31001 --disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection",
      },
    ]);
    expect(launch.dataDir).toBe(dataDir);
  });
});

describe("native Tauri configuration delivery", () => {
  const base = {
    app: {
      windows: [{ title: "Kiki", width: 800, height: 600, visible: false }],
    },
  };
  function resources() {
    return { ...fakeLaunch(), profileDir: resolve(tmpdir(), "owned profile") };
  }
  it("pairs each allocated port with its own profile without promoting ambient flags", () => {
    vi.stubEnv(
      "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
      "--no-sandbox --remote-debugging-port=1",
    );
    vi.stubEnv(
      "WEBVIEW2_USER_DATA_FOLDER",
      resolve(tmpdir(), "foreign-profile"),
    );
    const first = resources();
    const second = {
      ...resources(),
      profileDir: resolve(tmpdir(), "another owned profile"),
      endpoints: {
        ...first.endpoints!,
        cdpPort: 32001,
        cdpUrl: "http://127.0.0.1:32001",
      },
    };
    for (const selected of [first, second]) {
      const config = nativeTauriConfig(selected, base);
      expect(config.app.appDirectoriesOverride.localData).toBe(
        selected.profileDir,
      );
      expect(config.app.windows[0].additionalBrowserArgs).toBe(
        `--remote-debugging-port=${selected.endpoints!.cdpPort} --disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection`,
      );
      expect(config.build.devUrl).toBe(selected.endpoints!.frontendUrl);
      expect(config.app.windows[0]).toMatchObject(base.app.windows[0]);
    }
    expect(base.app.windows[0]).not.toHaveProperty("additionalBrowserArgs");
  });
  it.each([
    0,
    -1,
    1.5,
    NaN,
    65536,
  ])("rejects invalid allocated port %s", (cdpPort) => {
    const selected = resources();
    selected.endpoints!.cdpPort = cdpPort;
    expect(() => nativeTauriConfig(selected, base)).toThrow("endpoints");
  });
  it("rejects missing, duplicated or mismatched allocated endpoints", () => {
    const selected = resources();
    expect(() =>
      nativeTauriConfig({ ...selected, endpoints: undefined }, base),
    ).toThrow("endpoints");
    selected.endpoints!.cdpPort = selected.endpoints!.frontendPort;
    expect(() => nativeTauriConfig(selected, base)).toThrow("endpoints");
    selected.endpoints!.cdpPort = 31001;
    selected.endpoints!.cdpUrl = "http://foreign.example:31001";
    expect(() => nativeTauriConfig(selected, base)).toThrow("endpoints");
  });
  it.each([
    "",
    "relative-profile",
  ])("rejects invalid profile %s", (profileDir) => {
    expect(() =>
      nativeTauriConfig({ ...resources(), profileDir }, base),
    ).toThrow("absolute");
  });
  it.each([
    null,
    {},
    { app: {} },
    { app: { windows: [] } },
    { app: { windows: [null] } },
    { app: { windows: [{}, {}] } },
    { app: { windows: [{ dataDirectory: "ambient" }] } },
    { app: { windows: [{ additionalBrowserArgs: "--no-sandbox" }] } },
    {
      app: { windows: [{}], appDirectoriesOverride: { localData: "ambient" } },
    },
  ])("rejects incompatible base config %j", (template) => {
    expect(() => nativeTauriConfig(resources(), template)).toThrow(
      "configuration",
    );
  });
  it("rejects invalid selection before the launcher can spawn", async () => {
    const directory = await mkdtemp(join(tmpdir(), "kiki-invalid-config-"));
    try {
      const selected = {
        ...resources(),
        dataDir: join(directory, "owned-data"),
        profileDir: "relative",
        stdoutLogPath: join(directory, "stdout.log"),
        stderrLogPath: join(directory, "stderr.log"),
      };
      const spawnNative = vi.fn();
      await expect(
        startTauriDev(selected, {
          spawnNative: spawnNative as unknown as typeof spawn,
          snapshotOwnedProcessTree: async () => undefined,
        }),
      ).rejects.toThrow("absolute");
      expect(spawnNative).not.toHaveBeenCalled();
    } finally {
      await rm(directory, { recursive: true, force: true });
    }
  });
  it("leaves the ordinary development window and frontend defaults unchanged", async () => {
    const config = JSON.parse(
      await readFile(resolve("../crates/kiki-desktop/tauri.conf.json"), "utf8"),
    );
    expect(config.build.devUrl).toBe("http://localhost:1420");
    expect(config.app.appDirectoriesOverride).toBeUndefined();
    expect(config.app.windows).toEqual(base.app.windows);
  });
});

describe("qualification ownership failures", () => {
  it("rejects an occupied endpoint without stopping its owner", async () => {
    const server = createServer();
    await new Promise<void>((resolve) =>
      server.listen(0, "127.0.0.1", resolve),
    );
    try {
      const address = server.address();
      if (!address || typeof address === "string")
        throw new Error("missing fixture port");
      await expect(requireAvailablePort(address.port)).rejects.toThrow(
        "unoccupied endpoint",
      );
      expect(server.listening).toBe(true);
    } finally {
      await new Promise<void>((resolve) => server.close(() => resolve()));
    }
  });
  it("fails qualification and preserves data on uncertain shutdown", async () => {
    const launch = { ...fakeLaunch(), dataDir: "owned-data" };
    const remove = vi.fn();
    await expect(
      cleanupLaunch(launch, {
        stopProcessTree: vi.fn(async () => ({ stopped: false })),
        removeOwnedProfile: remove,
      }),
    ).rejects.toThrow("cleanup failed");
    expect(remove).not.toHaveBeenCalled();
  });
  it("removes owned data only after confirmed shutdown and propagates deletion failure", async () => {
    const launch = { ...fakeLaunch(), dataDir: "owned-data" };
    const remove = vi.fn(async (path: string) => {
      if (path === "owned-data") throw new Error("forced deletion failure");
    });
    await expect(
      cleanupLaunch(launch, {
        stopProcessTree: vi.fn(async () => ({ stopped: true })),
        removeOwnedProfile: remove,
      }),
    ).rejects.toThrow("forced deletion failure");
    expect(remove).toHaveBeenCalledWith(launch.profileDir);
    expect(remove).toHaveBeenCalledWith("owned-data");
  });
});

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

describe("runner-owned native startup cancellation", () => {
  it("awaits pending allocation on interruption and never launches afterward", async () => {
    const allocation = deferred<TauriLaunch>();
    const entered = deferred<void>();
    const launch = vi.fn(async () => fakeLaunch());
    const disposeResources = vi.fn(async () => undefined);
    const lifecycle = createNativeLifecycle({
      allocate: () => {
        entered.resolve();
        return allocation.promise;
      },
      launch,
      disposeResources,
      disposeLaunch: vi.fn(async () => undefined),
    });
    const cancelDone = deferred<void>();
    let cancelled = false;
    const cancel = Object.assign(cancelDone.promise, {
      resolve: () => {
        cancelled = true;
        cancelDone.resolve();
      },
      isDone: () => cancelled,
    });
    const require = createRequire(import.meta.url);
    const {
      TaskRunner,
    } = require("../node_modules/playwright/lib/runner/taskRunner.js");
    const errors: unknown[] = [];
    const runner = new TaskRunner(
      { onError: (error: unknown) => errors.push(error) },
      1000,
    );
    // The configured globalTeardown task is registered before globalSetup.
    runner.addTask({
      title: "native teardown",
      teardown: () => lifecycle.cleanup(),
    });
    runner.addTask({ title: "native setup", setup: () => lifecycle.start() });
    let finished = false;
    const run = runner.run({}, 0, cancel).then((status: string) => {
      finished = true;
      return status;
    });
    await entered.promise;
    cancel.resolve();
    await new Promise((resolve) => setTimeout(resolve, 10));
    expect(finished).toBe(false);
    allocation.resolve(fakeLaunch());
    expect(await run).toBe("interrupted");
    expect(errors).toEqual([]);
    expect(launch).not.toHaveBeenCalled();
    expect(disposeResources).toHaveBeenCalledTimes(1);
  });

  it("joins a pending launch and disposes the resulting owned tree exactly once", async () => {
    const pendingLaunch = deferred<TauriLaunch>();
    const entered = deferred<void>();
    const disposeLaunch = vi.fn(async () => undefined);
    const disposeResources = vi.fn(async () => undefined);
    const lifecycle = createNativeLifecycle({
      allocate: async () => fakeLaunch(),
      launch: () => {
        entered.resolve();
        return pendingLaunch.promise;
      },
      disposeLaunch,
      disposeResources,
    });
    const startup = lifecycle.start();
    await entered.promise;
    const cleanup = lifecycle.cleanup();
    expect(lifecycle.cleanup()).toBe(cleanup);
    expect(disposeLaunch).not.toHaveBeenCalled();
    const owned = fakeLaunch();
    pendingLaunch.resolve(owned);
    await startup;
    await cleanup;
    expect(disposeLaunch).toHaveBeenCalledExactlyOnceWith(owned);
    expect(disposeResources).not.toHaveBeenCalled();
  });

  it.each([
    "allocation",
    "launch",
  ])("teardown joins pending %s before exactly-once disposal", async (phase) => {
    const pending = deferred<TauriLaunch>();
    const entered = deferred<void>();
    const owned = fakeLaunch();
    const disposeResources = vi.fn(async () => undefined);
    const disposeLaunch = vi.fn(async () => undefined);
    const launch = vi.fn(async () => {
      if (phase === "launch") {
        entered.resolve();
        return pending.promise;
      }
      return owned;
    });
    const lifecycle = createNativeLifecycle({
      allocate: async () => {
        if (phase === "allocation") {
          entered.resolve();
          return pending.promise;
        }
        return owned;
      },
      launch,
      disposeResources,
      disposeLaunch,
    });
    const setup = lifecycle.start().then(() => undefined);
    await entered.promise;
    let finished = false;
    const teardown = teardownNativeLifecycle(lifecycle, setup).then(() => {
      finished = true;
    });
    expect(lifecycle.cancelled).toBe(true);
    await Promise.resolve();
    expect(finished).toBe(false);
    expect(disposeResources).not.toHaveBeenCalled();
    expect(disposeLaunch).not.toHaveBeenCalled();
    pending.resolve(owned);
    await teardown;
    await teardownNativeLifecycle(lifecycle, setup);
    expect(
      phase === "allocation" ? disposeResources : disposeLaunch,
    ).toHaveBeenCalledExactlyOnceWith(owned);
    expect(
      phase === "allocation" ? disposeLaunch : disposeResources,
    ).not.toHaveBeenCalled();
    expect(launch).toHaveBeenCalledTimes(phase === "allocation" ? 0 : 1);
  });

  it("cancellation before setup prevents resource allocation", async () => {
    const allocate = vi.fn(async () => fakeLaunch());
    const lifecycle = createNativeLifecycle({
      allocate,
      launch: async () => fakeLaunch(),
      disposeLaunch: async () => undefined,
      disposeResources: async () => undefined,
    });
    await lifecycle.cleanup();
    expect(await lifecycle.start()).toBeUndefined();
    expect(allocate).not.toHaveBeenCalled();
  });

  it("retains cleanup failure rather than returning a successful teardown", async () => {
    const lifecycle = createNativeLifecycle({
      allocate: async () => fakeLaunch(),
      launch: async () => fakeLaunch(),
      disposeLaunch: async () => {
        throw new Error("forced cleanup failure");
      },
      disposeResources: async () => undefined,
    });
    await lifecycle.start();
    await expect(lifecycle.cleanup()).rejects.toThrow("forced cleanup failure");
    await expect(lifecycle.cleanup()).rejects.toThrow("forced cleanup failure");
  });
});

describe("per-run native endpoints and startup grant", () => {
  it("holds distinct ports until release and refuses occupied selected CDP without adoption", async () => {
    const ports = await reserveNativeEndpoints();
    try {
      expect(
        new Set([ports.frontendPort, ports.cdpPort, ports.hmrPort]).size,
      ).toBe(3);
      for (const port of [ports.frontendPort, ports.cdpPort, ports.hmrPort])
        await expect(requireAvailablePort(port)).rejects.toThrow(
          "unoccupied endpoint",
        );
      await expect(reserveNativeEndpoints(ports.cdpPort)).rejects.toThrow(
        "unoccupied endpoint",
      );
      await expect(requireAvailablePort(ports.cdpPort)).rejects.toThrow(
        "unoccupied endpoint",
      );
      await ports.release([ports.frontendPort, ports.hmrPort]);
      await requireAvailablePort(ports.frontendPort);
      await requireAvailablePort(ports.hmrPort);
      await expect(requireAvailablePort(ports.cdpPort)).rejects.toThrow(
        "unoccupied endpoint",
      );
    } finally {
      await ports.release();
    }
    await requireAvailablePort(ports.frontendPort);
    await requireAvailablePort(ports.cdpPort);
    await requireAvailablePort(ports.hmrPort);
  });
  it("never grants child startup without captured ownership or after cancellation", async () => {
    const send = vi.fn((_message, callback) => {
      callback(null);
      return true;
    });
    const launch = fakeLaunch({ send });
    await expect(grantNativeStartup(launch, () => false)).rejects.toThrow(
      "ownership unavailable",
    );
    expect(send).not.toHaveBeenCalled();
    launch.rootProcessIdentity = { pid: 4242, creationDate: "root-created" };
    launch.ownedProcesses.set("4242|root-created", launch.rootProcessIdentity);
    await expect(grantNativeStartup(launch, () => true)).rejects.toThrow(
      "cancelled before child grant",
    );
    expect(send).not.toHaveBeenCalled();
    await grantNativeStartup(launch, () => false);
    expect(send).toHaveBeenCalledTimes(1);
  });
  it("fresh listener proof accounts for children born after the prior snapshot without adopting foreign identities", async () => {
    const endpoints = await reserveNativeEndpoints();
    try {
      const launch = { ...fakeLaunch(), endpoints };
      launch.rootProcessIdentity = { pid: 4242, creationDate: "root-created" };
      launch.ownedProcesses.set(
        "4242|root-created",
        launch.rootProcessIdentity,
      );
      expect(launch.ownedProcesses.has("4343|new-child-created")).toBe(false);
      const line = (
        port: number,
        identity = "4242|root-created",
        status = "OWNED",
      ) =>
        `PROCESS|4242|root-created\nPROCESS|4343|new-child-created\n${status}|${port}|${identity}\nDIAGNOSTIC|{"complete":true}`;
      await expect(
        nativeListenersReady(launch, async () => "PROCESS|4242|root-created"),
      ).resolves.toBe(false);
      await expect(
        nativeListenersReady(launch, async () => line(endpoints.frontendPort)),
      ).resolves.toBe(false);
      await expect(
        nativeListenersReady(launch, async () =>
          line(endpoints.cdpPort, "9999|foreign-created", "FOREIGN"),
        ),
      ).rejects.toThrow("captured owned");
      await expect(
        nativeListenersReady(launch, async () =>
          line(endpoints.cdpPort, "4242|reused-created"),
        ),
      ).rejects.toThrow("captured owned");
      const rows = [
        line(endpoints.frontendPort),
        line(endpoints.hmrPort),
        line(endpoints.cdpPort, "4343|new-child-created"),
      ].join("\n");
      await expect(
        nativeListenersReady(launch, async () => rows),
      ).resolves.toBe(true);
      expect(launch.ownedProcesses.has("4343|new-child-created")).toBe(true);
      await expect(
        nativeListenersReady(launch, async () =>
          line(endpoints.cdpPort, "4343|new-child-created", "FOREIGN"),
        ),
      ).rejects.toThrow("captured owned");
      await expect(
        nativeListenersReady(launch, async () =>
          line(endpoints.cdpPort, "4343|unavailable", "PENDING"),
        ),
      ).resolves.toBe(false);
    } finally {
      await endpoints.release();
    }
  });
});

it("cleanup replaces interrupted observations only for an exact live root; identity loss stays fatal", async () => {
  const launch = fakeLaunch();
  launch.rootProcessIdentity = { pid: 4242, creationDate: "root-created" };
  launch.ownedProcesses.set("4242|root-created", launch.rootProcessIdentity);
  await snapshotOwnedProcessTree(
    launch,
    async () => {
      throw new Error("interrupted query");
    },
    "win32",
  );
  expect(launch.processTreeSnapshotError).toBe("interrupted query");
  await snapshotOwnedProcessTree(
    launch,
    async () => "4242|root-created\n4343|child-created",
    "win32",
  );
  expect(launch.processTreeSnapshotError).toBeNull();
  expect(launch.ownedProcesses.has("4343|child-created")).toBe(true);
  await snapshotOwnedProcessTree(
    launch,
    async () => "4242|reused-created",
    "win32",
  );
  expect(launch.processTreeSnapshotError).toContain("identity changed");
  expect(launch.ownedProcesses.has("4242|reused-created")).toBe(false);
  const query = vi.fn(async () => "4242|root-created");
  await snapshotOwnedProcessTree(launch, query, "win32");
  expect(query).not.toHaveBeenCalled();
  expect(launch.processTreeSnapshotError).toContain("identity changed");
  const exited = fakeLaunch({ exitCode: 130 });
  exited.processTreeSnapshotError = "exited root cannot be confirmed";
  await snapshotOwnedProcessTree(exited, query, "win32");
  expect(query).not.toHaveBeenCalled();
  expect(exited.processTreeSnapshotError).toBe(
    "exited root cannot be confirmed",
  );
});

async function startOwnedListenerFixture() {
  const endpoints = await reserveNativeEndpoints();
  await endpoints.release();
  const script =
    'const net=require("node:net");const servers=JSON.parse(process.env.OWNED_FIXTURE_PORTS).map(port=>net.createServer(socket=>socket.destroy()));Promise.all(servers.map((server,index)=>new Promise((resolve,reject)=>{server.once("error",reject);server.listen(JSON.parse(process.env.OWNED_FIXTURE_PORTS)[index],"127.0.0.1",resolve)}))).then(()=>process.send({ready:true})).catch(error=>{process.send({error:String(error)});process.exit(1)})';
  const child = spawn(process.execPath, ["-e", script], {
    stdio: ["ignore", "ignore", "ignore", "ipc"],
    windowsHide: true,
    env: {
      ...process.env,
      OWNED_FIXTURE_PORTS: JSON.stringify([
        endpoints.frontendPort,
        endpoints.cdpPort,
        endpoints.hmrPort,
      ]),
    },
  });
  try {
    await new Promise<void>((resolve, reject) => {
      child.once("error", reject);
      child.once("exit", () =>
        reject(new Error("Owned listener fixture exited before readiness")),
      );
      child.once("message", (message) => {
        if (
          typeof message === "object" &&
          message !== null &&
          "ready" in message
        )
          resolve();
        else reject(new Error("Owned listener fixture could not bind"));
      });
    });
    return { child, endpoints };
  } catch (error) {
    if (child.exitCode === null) {
      child.kill();
      await waitForExit(child);
    }
    throw error;
  }
}

it.runIf(process.platform === "win32")(
  "reads selected IPv4 and IPv6 listener ports and their owner from Windows",
  async () => {
    const servers = [createServer(), createServer()];
    try {
      const ports: number[] = [];
      for (const [index, host] of ["127.0.0.1", "::1"].entries()) {
        const server = servers[index];
        await new Promise<void>((resolve, reject) => {
          server.once("error", reject);
          server.listen(0, host, resolve);
        });
        const address = server.address();
        if (!address || typeof address === "string")
          throw new Error("Missing listener port");
        ports.push(address.port);
      }
      const source = join(
        dirname(fileURLToPath(import.meta.url)),
        "WindowsTcpListeners.cs",
      );
      const output = await runPowerShell(
        `Add-Type -LiteralPath '${source.replaceAll("'", "''")}' -ErrorAction Stop; ` +
          `[WindowsTcpListeners]::Read(@(0,${ports.join(",")})) | ForEach-Object { "$($_.LocalPort)|$($_.OwningProcess)" }`,
      );
      expect(output.trim().split(/\r?\n/).sort()).toEqual(
        ports.map((port) => `${port}|${process.pid}`).sort(),
      );
    } finally {
      await Promise.all(
        servers
          .filter((server) => server.listening)
          .map(
            (server) =>
              new Promise<void>((resolve) => server.close(() => resolve())),
          ),
      );
    }
  },
);

it.runIf(process.platform === "win32")(
  "verifies a real owned listener child created after root capture",
  async ({ onTestFailed }) => {
    const launch = fakeLaunch({ pid: process.pid });
    const started = performance.now();
    const phases: Record<string, number> = { rootCapture: 0 };
    onTestFailed(() => {
      console.error(
        "Windows listener ownership timing (ms)",
        JSON.stringify({
          phases,
          elapsed: Math.round(performance.now() - started),
          readiness: launch.measurement?.queries.readiness?.last,
        }),
      );
    });
    const creationDate = getCreationDate(process.pid);
    launch.rootProcessIdentity = { pid: process.pid, creationDate };
    launch.ownedProcesses.set(
      `${process.pid}|${creationDate}`,
      launch.rootProcessIdentity,
    );
    phases.fixtureStart = Math.round(performance.now() - started);
    const fixture = await startOwnedListenerFixture();
    try {
      launch.endpoints = fixture.endpoints;
      expect(
        [...launch.ownedProcesses.values()].some(
          (row) => row.pid === fixture.child.pid,
        ),
      ).toBe(false);
      phases.readiness = Math.round(performance.now() - started);
      await expect(nativeListenersReady(launch)).resolves.toBe(true);
      expect(
        [...launch.ownedProcesses.values()].some(
          (row) => row.pid === fixture.child.pid,
        ),
      ).toBe(true);
    } finally {
      phases.cleanup = Math.round(performance.now() - started);
      if (fixture.child.exitCode === null) {
        fixture.child.kill();
        await waitForExit(fixture.child);
      }
    }
  },
);

it.runIf(process.platform === "win32")(
  "rejects real live listeners outside the captured root without stopping either owner",
  async () => {
    const otherRoot = spawn(
      "powershell.exe",
      [
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        // Win32_Process.CreationDate truncates the kernel timestamp to microseconds.
        `$start = [Diagnostics.Process]::GetCurrentProcess().StartTime.ToUniversalTime()
[Console]::WriteLine($start.AddTicks(-($start.Ticks % 10)).ToString('o'))
Start-Sleep -Seconds 60`,
      ],
      { stdio: ["ignore", "pipe", "inherit"], windowsHide: true },
    );
    await once(otherRoot, "spawn");
    const children: ChildProcess[] = [otherRoot];
    try {
      const fixture = await startOwnedListenerFixture();
      children.push(fixture.child);
      if (otherRoot.pid === undefined)
        throw new Error("Missing owned sleeping fixture PID");
      const lines = createInterface({ input: otherRoot.stdout });
      let creationDate: string | undefined;
      try {
        for await (const line of lines) {
          creationDate = line;
          break;
        }
      } finally {
        lines.close();
      }
      if (
        !creationDate ||
        !/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{7}Z$/.test(creationDate)
      )
        throw new Error(
          "Missing Windows creation timestamp from the fixture root",
        );
      const launch = fakeLaunch({ pid: otherRoot.pid });
      launch.rootProcessIdentity = { pid: otherRoot.pid, creationDate };
      launch.ownedProcesses.set(
        `${otherRoot.pid}|${creationDate}`,
        launch.rootProcessIdentity,
      );
      launch.endpoints = fixture.endpoints;
      await expect(nativeListenersReady(launch)).rejects.toThrow(
        "captured owned",
      );
      expect(otherRoot.exitCode).toBeNull();
      expect(fixture.child.exitCode).toBeNull();
      await expect(
        requireAvailablePort(fixture.endpoints.cdpPort),
      ).rejects.toThrow("unoccupied endpoint");
    } finally {
      await Promise.all(
        children.map(async (child) => {
          if (child.exitCode === null && child.kill()) await waitForExit(child);
        }),
      );
    }
  },
);

describe("native readiness diagnostics", () => {
  const rootDate = "2026-10-29T17:01:47.5739780Z";
  const childDate = "2026-10-29T17:01:48.0000000Z";
  function trackedLaunch() {
    const launch = fakeLaunch();
    launch.rootProcessIdentity = { pid: 4242, creationDate: rootDate };
    launch.ownedProcesses.set("4242|" + rootDate, launch.rootProcessIdentity);
    return launch;
  }
  function snapshot(
    missing: number[] = [],
    metadata: unknown = { complete: true, webviews: [] },
  ) {
    return [
      "PROCESS|4242|" + rootDate,
      "PROCESS|4343|" + childDate,
      ...[31000, 31001, 31002]
        .filter((port) => !missing.includes(port))
        .map((port) => "OWNED|" + port + "|4343|" + childDate),
      "DIAGNOSTIC|" + JSON.stringify(metadata),
    ].join("\n");
  }

  it.each([
    ["false", '{"complete":false}'],
    ["missing field", "{}"],
    ["string", '{"complete":"true"}'],
    ["number", '{"complete":1}'],
    ["null", '{"complete":null}'],
    ["malformed", "{"],
    ["unavailable", null],
  ])("denies all owned rows with %s completeness", async (_name, metadata) => {
    const output = snapshot()
      .split("\n")
      .filter((line) => !line.startsWith("DIAGNOSTIC|"));
    if (metadata !== null) output.push("DIAGNOSTIC|" + metadata);
    await expect(
      nativeListenersReady(trackedLaunch(), async () => output.join("\n")),
    ).resolves.toBe(false);
  });

  it("requires completeness independently of ownership and empty observations", async () => {
    await expect(
      nativeListenersReady(trackedLaunch(), async () => snapshot()),
    ).resolves.toBe(true);
    await expect(
      nativeListenersReady(trackedLaunch(), async () =>
        snapshot([31000, 31001, 31002]),
      ),
    ).resolves.toBe(false);
    await expect(
      nativeListenersReady(trackedLaunch(), async () =>
        snapshot([], { complete: false }).replace(
          "OWNED|31001",
          "FOREIGN|31001",
        ),
      ),
    ).rejects.toThrow("captured owned");
    await expect(
      nativeListenersReady(trackedLaunch(), async () =>
        snapshot([], { complete: false }).replace(
          "OWNED|31001",
          "INVALID|31001",
        ),
      ),
    ).rejects.toThrow("Malformed native listener");
  });

  it.runIf(process.platform === "win32").each([
    ["CimJob_AccessDenied", "PermissionDenied"],
    ["CimJob_AccessDenied", "ObjectNotFound"],
    ["CmdletizationQuery_NotFound_LocalPort", "PermissionDenied"],
  ])(
    "rejects generated producer error %s/%s despite all owned listeners",
    async (id, category) => {
      const launch = trackedLaunch();
      await expect(
        nativeListenersReady(
          launch,
          syntheticListenerQuery(launch, id, category),
        ),
      ).rejects.toThrow(id);
      expect(launch.readinessObservation?.listenerQuery).toBe("failed");
      expect(launch.measurement?.queries.readiness?.last?.state).toBe("failed");
    },
  );

  it.runIf(process.platform === "win32")(
    "accepts the exact benign producer error as a complete empty snapshot",
    async () => {
      const launch = trackedLaunch();
      await expect(
        nativeListenersReady(
          launch,
          syntheticListenerQuery(
            launch,
            undefined,
            undefined,
            [31000, 31001, 31002],
          ),
        ),
      ).resolves.toBe(false);
      expect(launch.readinessObservation?.listenerQuery).toBe("complete");
      expect(launch.readinessObservation?.listeners.cdp.state).toBe("absent");
    },
  );

  it.each([
    [31000, "frontend"],
    [31001, "cdp"],
    [31002, "hmr"],
  ])("distinguishes missing owned listener %s (%s) before any HTTP probe", async (port, label) => {
    const launch = trackedLaunch();
    const fetcher = vi.fn();
    vi.stubGlobal("fetch", fetcher);
    try {
      await expect(
        nativeListenersReady(launch, async () => snapshot([Number(port)])),
      ).resolves.toBe(false);
      expect(launch).toHaveProperty(
        "readinessObservation.listeners." + label + ".state",
        "absent",
      );
      expect(launch).toHaveProperty("readinessObservation.probe.attempts", 0);
      expect(fetcher).not.toHaveBeenCalled();
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("preserves unknown when snapshot completeness cannot be established", async () => {
    const launch = trackedLaunch();
    await nativeListenersReady(launch, async () =>
      snapshot([31001], { complete: false }),
    );
    expect(launch).toHaveProperty(
      "readinessObservation.listeners.cdp.state",
      "unknown",
    );
    const failedQuery = new Error("private query detail");
    await expect(
      nativeListenersReady(launch, async () => {
        throw failedQuery;
      }),
    ).rejects.toBe(failedQuery);
    expect(launch).toHaveProperty(
      "readinessObservation.listeners.frontend.state",
      "unknown",
    );
  });

  it.each([
    [
      "HTTP",
      async () => new Response("", { status: 503 }),
      { state: "http-error", httpStatus: 503 },
    ],
    [
      "network",
      async () => {
        throw new TypeError("secret URL", {
          cause: { code: "ECONNREFUSED", private: "secret" },
        });
      },
      { state: "error", errorClass: "TypeError", errorCode: "ECONNREFUSED" },
    ],
    [
      "timeout",
      async () => {
        throw new DOMException("secret URL", "TimeoutError");
      },
      { state: "error", errorClass: "TimeoutError" },
    ],
  ])("retains attempted %s failure without changing readiness", async (_name, fetcher, expected) => {
    const launch = trackedLaunch();
    const previous = process.env.CDP_ENDPOINT_URL;
    process.env.CDP_ENDPOINT_URL = "http://127.0.0.1:31001";
    vi.stubGlobal("fetch", vi.fn(fetcher));
    try {
      await nativeListenersReady(launch, async () => snapshot());
      await expect(probeOwnedLaunchReadiness(launch)).resolves.toEqual({
        ready: false,
        spawnError: null,
        exitCode: null,
      });
      expect(launch).toHaveProperty(
        "readinessObservation.probe",
        expect.objectContaining({ attempts: 1, ...expected }),
      );
      expect(JSON.stringify(launch)).not.toContain("secret URL");
      await nativeListenersReady(launch, async () => snapshot([31002]));
      expect(launch).toHaveProperty("readinessObservation.probe.attempts", 1);
    } finally {
      if (previous === undefined) delete process.env.CDP_ENDPOINT_URL;
      else process.env.CDP_ENDPOINT_URL = previous;
      vi.unstubAllGlobals();
    }
  });

  it("bounds and redacts diagnostic metadata and admits only freshly validated owned WebViews", async () => {
    const launch = trackedLaunch();
    const browser = (pid: number) => ({
      pid,
      parentPid: 4242,
      creationDate: childDate,
      name: "msedgewebview2.exe",
      argumentsAvailable: true,
      remotePorts: [9222, 31001],
      processType: "secret-type",
      profileMatch: "secret-profile",
      commandLine: "SECRET" + "x".repeat(12000),
      environment: { token: "SECRET" },
    });
    const data = snapshot([], {
      complete: true,
      webviews: [
        browser(99999),
        ...Array.from({ length: 20 }, () => browser(4343)),
      ],
      webviewsTruncated: true,
      raw: "SECRET",
    });
    await expect(nativeListenersReady(launch, async () => data)).resolves.toBe(
      true,
    );
    const diagnostic = (
      launch as unknown as {
        readinessObservation: {
          webviews: { records: Array<{ pid: number }>; truncated: boolean };
        };
      }
    ).readinessObservation;
    expect(diagnostic.webviews.records.length).toBeLessThanOrEqual(8);
    expect(diagnostic.webviews.records.every((row) => row.pid === 4343)).toBe(
      true,
    );
    expect(diagnostic.webviews.truncated).toBe(true);
    const rendered = JSON.stringify(diagnostic);
    expect(rendered.length).toBeLessThan(8192);
    expect(rendered).not.toMatch(/SECRET|secret-type|secret-profile|99999/);
    expect(rendered).toContain('"listenerPortCoverage":"selected-only"');
  });

  it("retains foreign-listener rejection without exposing foreign browser arguments", async () => {
    const launch = trackedLaunch();
    await expect(
      nativeListenersReady(launch, async () =>
        snapshot().replace("OWNED|31001|4343", "FOREIGN|31001|99999"),
      ),
    ).rejects.toThrow("captured owned application tree");
    expect(launch).toHaveProperty(
      "readinessObservation.listeners.cdp.state",
      "foreign",
    );
  });

  it.runIf(process.platform === "win32")(
    "sanitizes browser flags through the actual existing PowerShell snapshot path",
    async () => {
      const launch = trackedLaunch();
      const fixture = String.raw`
$fixtureProcesses = @(
 [pscustomobject]@{ProcessId=4242;ParentProcessId=1;CreationDate=[DateTime]::Parse('2026-10-29T17:01:47.5739780Z');Name='node.exe';CommandLine='SECRET'},
 [pscustomobject]@{ProcessId=4343;ParentProcessId=4242;CreationDate=[DateTime]::Parse('2026-10-29T17:01:48.0000000Z');Name='msedgewebview2.exe';CommandLine='browser --remote-debugging-port=9222 --remote-debugging-port=31001 --type=renderer --user-data-dir="C:\temp\owned-e2e-profile" --token=SECRET'}
)
function Get-CimInstance { param($ClassName,$Filter,$ErrorAction) if($Filter){$fixtureProcesses[0]}else{$fixtureProcesses} }
function Add-Type { throw 'Exercise the NetTCPIP fallback' }
function Get-NetTCPConnection { param($LocalPort,$State,$ErrorAction,$ErrorVariable) foreach($p in $LocalPort){[pscustomobject]@{LocalPort=$p;OwningProcess=4343}} }
`;
      const query = async (script: string) =>
        execFileSync(
          "powershell.exe",
          ["-NoProfile", "-NonInteractive", "-Command", fixture + script],
          { encoding: "utf8", windowsHide: true },
        );
      await expect(nativeListenersReady(launch, query)).resolves.toBe(true);
      expect(launch).toHaveProperty(
        "readinessObservation.webviews.records.0",
        expect.objectContaining({
          pid: 4343,
          parentPid: 4242,
          name: "msedgewebview2.exe",
          remotePorts: [9222, 31001],
          processType: "renderer",
          profileMatch: "match",
          listenerPorts: [31000, 31001, 31002],
        }),
      );
      expect(JSON.stringify(launch)).not.toContain("SECRET");
    },
  );

  it("keeps malformed diagnostic metadata non-authorizing and unknown", async () => {
    const launch = trackedLaunch();
    await expect(
      nativeListenersReady(launch, async () =>
        snapshot([], {
          complete: true,
          webviews: [{ pid: { toString: null }, name: { toString: null } }],
        }),
      ),
    ).resolves.toBe(true);
    expect(launch).toHaveProperty("readinessObservation.webviews.records", []);
    await expect(
      nativeListenersReady(launch, async () =>
        snapshot().replace(/DIAGNOSTIC\|.*/, "DIAGNOSTIC|{invalid"),
      ),
    ).resolves.toBe(false);
    expect(launch).toHaveProperty(
      "readinessObservation.listenerQuery",
      "unknown",
    );
    expect(launch).toHaveProperty(
      "readinessObservation.webviews.state",
      "unknown",
    );
  });

  it("does not report a pending browser listener as validated owned binding", async () => {
    const launch = trackedLaunch();
    const metadata = {
      complete: true,
      webviews: [
        {
          pid: 4343,
          parentPid: 4242,
          creationDate: childDate,
          name: "msedgewebview2.exe",
          argumentsAvailable: false,
          remotePorts: [31001],
          processType: "SECRET",
          profileMatch: "match",
        },
      ],
    };
    const rows =
      snapshot([], metadata).replace(
        "OWNED|31001|4343|" + childDate,
        "OWNED|31001|4242|" + rootDate,
      ) +
      "\nPENDING|31001|4343|" +
      childDate;
    await expect(nativeListenersReady(launch, async () => rows)).resolves.toBe(
      true,
    );
    expect(launch).toHaveProperty(
      "readinessObservation.webviews.records.0.listenerPorts",
      [31000, 31002],
    );
    expect(launch).toHaveProperty(
      "readinessObservation.webviews.records.0.profileMatch",
      "unavailable",
    );
    expect(JSON.stringify(launch)).not.toContain("SECRET");
  });

  it("keeps healthy-launch checks authoritative even after HTTP success", async () => {
    const launch = trackedLaunch();
    const previous = process.env.CDP_ENDPOINT_URL;
    process.env.CDP_ENDPOINT_URL = "http://127.0.0.1:31001";
    vi.stubGlobal("fetch", async () => {
      Object.assign(launch.process, { exitCode: 17 });
      return new Response("", { status: 200 });
    });
    try {
      await expect(probeOwnedLaunchReadiness(launch)).resolves.toEqual({
        ready: false,
        spawnError: null,
        exitCode: 17,
      });
      expect(launch).toHaveProperty("readinessObservation.probe", {
        attempts: 1,
        state: "ok",
        httpStatus: 200,
      });
    } finally {
      if (previous === undefined) delete process.env.CDP_ENDPOINT_URL;
      else process.env.CDP_ENDPOINT_URL = previous;
      vi.unstubAllGlobals();
    }
  });

  it("preserves the original startup error and both log tails alongside bounded observations", async () => {
    const directory = await mkdtemp(join(tmpdir(), "kiki-readiness-message-"));
    expect(dirname(directory)).toBe(resolve(tmpdir()));
    const launch = trackedLaunch();
    launch.stdoutLogPath = join(directory, "out.log");
    launch.stderrLogPath = join(directory, "err.log");
    try {
      await writeFile(launch.stdoutLogPath, "stdout marker");
      await writeFile(launch.stderrLogPath, "stderr marker");
      await nativeListenersReady(launch, async () => snapshot([31001]));
      const error = await startupFailure("original readiness failure", launch);
      expect(error.message).toMatch(
        /^original readiness failure\nReadiness observation:/,
      );
      expect(error.message).toContain('"attempts":0');
      expect(error.message).toContain('"state":"absent"');
      expect(error.message).toContain("stdout marker");
      expect(error.message).toContain("stderr marker");
    } finally {
      await rm(directory, { recursive: true, force: true });
    }
  });

  it.runIf(process.platform === "win32")(
    "rejects real snapshot query errors while treating explicit no-match as absent",
    async () => {
      for (const [id, category, state] of [
        ["CmdletizationQuery_NotFound_LocalPort", "ObjectNotFound", "absent"],
        ["CimJob_AccessDenied", "PermissionDenied", "unknown"],
      ]) {
        const launch = trackedLaunch();
        const query = syntheticListenerQuery(launch, id, category, [31001]);
        if (state === "unknown") {
          await expect(nativeListenersReady(launch, query)).rejects.toThrow(id);
        } else {
          await expect(nativeListenersReady(launch, query)).resolves.toBe(
            false,
          );
        }
        expect(launch).toHaveProperty(
          "readinessObservation.listeners.cdp.state",
          state,
        );
      }
    },
  );
});

describe("bounded native query measurement", () => {
  function queryChild() {
    const child = new EventEmitter() as ChildProcess;
    child.stdout = new EventEmitter() as unknown as ChildProcess["stdout"];
    child.stderr = new EventEmitter() as unknown as ChildProcess["stderr"];
    child.kill = vi.fn(() => false);
    return child;
  }
  function invoke(
    launch: TauriLaunch,
    child: ChildProcess,
    script = "Write-Output 'unchanged'",
  ) {
    const spawnQuery = vi.fn(() => child) as unknown as typeof spawn;
    return {
      result: runPowerShell(script, 5000, {
        launch,
        role: "readiness",
        spawnQuery,
      }),
      spawnQuery,
    };
  }
  function marker(child: ChildProcess, text: string) {
    child.stderr?.emit("data", Buffer.from(text));
  }
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("separates chunked timing stderr from unchanged ownership stdout and records close", async () => {
    const launch = fakeLaunch(),
      child = queryChild();
    const { result, spawnQuery } = invoke(launch, child);
    child.emit("spawn");
    marker(child, "KIKI_QUERY_V1|1|ent");
    marker(child, "ry|begin|0\r\nKIKI_QUERY_V1|1|processes|end|12\n");
    child.stdout?.emit("data", Buffer.from("PROCESS|4242|original\n"));
    child.emit("exit", 0);
    child.emit("close", 0);
    await expect(result).resolves.toBe("PROCESS|4242|original\n");
    expect(spawnQuery).toHaveBeenCalledOnce();
    const args = vi.mocked(spawnQuery).mock.calls[0];
    expect(args[0]).toBe("powershell.exe");
    expect(args[1]?.slice(0, 3)).toEqual([
      "-NoProfile",
      "-NonInteractive",
      "-Command",
    ]);
    expect(args[1]?.[3]).toContain("Stopwatch");
    const record = launch.measurement?.queries.readiness?.last;
    expect(record?.state).toBe("completed");
    expect(record?.events.map((e) => e.kind)).toEqual([
      "invoke",
      "spawn",
      "marker",
      "marker",
      "exit",
      "close",
    ]);
    expect(record?.events[3]).toMatchObject({
      stage: "processes",
      boundary: "end",
      scriptMs: 12,
    });
  });

  it("keeps non-marker errors byte-for-byte and retains the last failure after success", async () => {
    const launch = fakeLaunch(),
      first = queryChild();
    const failure = invoke(launch, first).result;
    marker(first, "original error\nKIKI_QUERY_V1|1|entry|begin|0\n");
    marker(
      first,
      "KIKI_QUERY_V1|2|entry|end|5\nKIKI_QUERY_V1|1|untrusted|end|5\n",
    );
    first.emit("close", 1);
    await expect(failure).rejects.toThrow(
      "original error\nKIKI_QUERY_V1|2|entry|end|5\nKIKI_QUERY_V1|1|untrusted|end|5",
    );
    const second = queryChild(),
      success = invoke(launch, second).result;
    second.emit("close", 0);
    await success;
    expect(launch.measurement?.queries.readiness?.last.id).toBe(2);
    expect(launch.measurement?.queries.readiness?.failed?.id).toBe(1);
    expect(serializeNativeEvidence(launch)).not.toContain("original error");
  });

  it("times out without waiting for exit/close and retains partial stages and the kill result", async () => {
    vi.useFakeTimers();
    const launch = fakeLaunch(),
      child = queryChild();
    const promise = invoke(launch, child).result;
    const rejection = expect(promise).rejects.toThrow(
      "PowerShell process query timed out after 5000ms",
    );
    child.emit("spawn");
    marker(
      child,
      "KIKI_QUERY_V1|1|entry|begin|0\nKIKI_QUERY_V1|1|listeners|begin|1\n",
    );
    await vi.advanceTimersByTimeAsync(5000);
    await rejection;
    expect(child.kill).toHaveBeenCalledOnce();
    expect(launch.measurement?.queries.readiness?.last).toMatchObject({
      state: "timed-out",
    });
    expect(
      launch.measurement?.queries.readiness?.last.events.at(-1),
    ).toMatchObject({ kind: "kill", result: false });
    child.emit("exit", 0);
    child.emit("close", 0);
    expect(launch.measurement?.queries.readiness?.last.state).toBe("timed-out");
    expect(
      launch.measurement?.queries.readiness?.last.events.at(-1)?.kind,
    ).toBe("close");
  });

  it("distinguishes process exit from pipe close without extending the deadline", async () => {
    vi.useFakeTimers();
    const launch = fakeLaunch(),
      child = queryChild();
    const promise = invoke(launch, child).result;
    const rejection = expect(promise).rejects.toThrow("timed out after 5000ms");
    child.emit("spawn");
    child.emit("exit", 0);
    await vi.advanceTimersByTimeAsync(5000);
    await rejection;
    expect(
      launch.measurement?.queries.readiness?.last.events.map((e) => e.kind),
    ).toEqual(["invoke", "spawn", "exit", "timeout", "kill"]);
  });

  it("preserves thrown spawn errors and bounds marker floods without copying arbitrary text", async () => {
    const launch = fakeLaunch(),
      original = new Error("SECRET spawn detail");
    await expect(
      runPowerShell("", 5000, {
        launch,
        role: "ownership",
        spawnQuery: (() => {
          throw original;
        }) as typeof spawn,
      }),
    ).rejects.toBe(original);
    const child = queryChild(),
      promise = invoke(launch, child).result;
    marker(child, "SECRET ordinary stderr\n");
    for (let n = 0; n < 100; n++)
      marker(child, "KIKI_QUERY_V1|2|format|begin|1\n");
    child.emit("close", 0);
    await promise;
    const last = launch.measurement?.queries.readiness?.last;
    expect(last?.events.length).toBeLessThanOrEqual(24);
    expect(last?.droppedEvents).toBeGreaterThan(0);
    expect(serializeNativeEvidence(launch)).not.toContain("SECRET");
  });

  it("exports both existing identity cuts even when cleanup fails, without permitting removal", async () => {
    const launch = fakeLaunch();
    launch.rootProcessIdentity = {
      pid: 4242,
      creationDate: "2026-10-29T18:12:46.3273530Z",
    };
    launch.ownedProcesses.set("root", launch.rootProcessIdentity);
    let evidence = "";
    const remove = vi.fn(async () => undefined);
    await expect(
      cleanupLaunch(launch, {
        stopProcessTree: vi.fn(async () => {
          launch.ownedProcesses.set("child", {
            pid: 4343,
            creationDate: "2026-10-29T18:12:47.3273530Z",
          });
          return { stopped: false, warning: "unconfirmed" };
        }),
        removeOwnedProfile: remove,
        writeEvidence: async () => {
          evidence = serializeNativeEvidence(launch);
        },
      }),
    ).rejects.toThrow("unconfirmed");
    expect(remove).not.toHaveBeenCalled();
    const data = JSON.parse(evidence);
    expect(data.cleanup).toBe("failed");
    expect(data.authority).toBe("observation-only");
    expect(
      data.cuts.map((cut: { totalCount: number }) => cut.totalCount),
    ).toEqual([1, 2]);
    expect(
      data.cuts[1].identities.map((row: { pid: number }) => row.pid),
    ).toEqual([4242, 4343]);
    expect(data).not.toHaveProperty("captureTime");
  });

  it("does not let evidence write failure mask shutdown errors or change successful cleanup", async () => {
    const warning = vi
      .spyOn(console, "warn")
      .mockImplementation(() => undefined);
    const original = new Error("original shutdown failure"),
      launch = fakeLaunch();
    const remove = vi.fn(async () => undefined);
    const write = vi.fn(async () => {
      throw Object.assign(new Error("SECRET path"), { code: "EACCES" });
    });
    await expect(
      cleanupLaunch(launch, {
        stopProcessTree: async () => {
          throw original;
        },
        removeOwnedProfile: remove,
        writeEvidence: write,
      }),
    ).rejects.toBe(original);
    expect(remove).not.toHaveBeenCalled();
    const okay = fakeLaunch();
    await expect(
      cleanupLaunch(okay, {
        stopProcessTree: async () => ({ stopped: true }),
        removeOwnedProfile: remove,
        writeEvidence: write,
      }),
    ).resolves.toBeUndefined();
    expect(remove).toHaveBeenCalledOnce();
    expect(JSON.stringify(warning.mock.calls)).not.toContain("SECRET");
    expect(JSON.stringify(warning.mock.calls)).toContain("EACCES");
  });

  it("caps identities and total UTF-8 bytes, marking unknown and truncation explicitly", async () => {
    const launch = fakeLaunch();
    for (let n = 1; n <= 2000; n++)
      launch.ownedProcesses.set(String(n), {
        pid: n,
        creationDate: "2026-10-29T18:12:46.3273530Z",
      });
    launch.ownedProcesses.set("invalid", {
      pid: 9999,
      creationDate: "SECRET invalid date",
    });
    let evidence = "";
    await expect(
      cleanupLaunch(launch, {
        stopProcessTree: async () => ({ stopped: false }),
        removeOwnedProfile: vi.fn(),
        writeEvidence: async () => {
          evidence = serializeNativeEvidence(launch);
        },
      }),
    ).rejects.toThrow("not confirmed stopped");
    const data = JSON.parse(evidence);
    expect(Buffer.byteLength(evidence, "utf8")).toBeLessThanOrEqual(64 * 1024);
    expect(data.cuts).toHaveLength(2);
    expect(
      data.cuts.reduce(
        (total: number, cut: { identities: unknown[] }) =>
          total + cut.identities.length,
        0,
      ),
    ).toBeLessThanOrEqual(256);
    for (const cut of data.cuts) {
      expect(cut.identities.length).toBeLessThanOrEqual(256);
      expect(cut.totalCount).toBe(2001);
      expect(cut.truncated).toBe(true);
      expect(cut.unknown).toBe(true);
    }
    expect(evidence).not.toContain("SECRET");
  });

  it("writes only a new run-owned evidence leaf and preserves an occupied leaf", async () => {
    const dir = await mkdtemp(join(tmpdir(), "kiki-evidence-test-"));
    try {
      const launch = fakeLaunch();
      launch.evidencePath = join(dir, "evidence.json");
      const operations = {
        stopProcessTree: vi.fn(async () => ({ stopped: true })),
        removeOwnedProfile: vi.fn(async () => undefined),
      };
      await cleanupLaunch(launch, operations);
      const first = await readFile(launch.evidencePath, "utf8");
      expect(JSON.parse(first).cuts).toHaveLength(2);
      const warning = vi
        .spyOn(console, "warn")
        .mockImplementation(() => undefined);
      await cleanupLaunch(launch, operations);
      expect(await readFile(launch.evidencePath, "utf8")).toBe(first);
      expect(JSON.stringify(warning.mock.calls)).toContain("EEXIST");
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });
});

it("records listener lookup and process identity checks with fixed stage markers", async () => {
  const launch = fakeLaunch();
  const root = { pid: 4242, creationDate: "2026-10-29T18:12:46.3273530Z" };
  launch.rootProcessIdentity = root;
  launch.ownedProcesses.set(String(root.pid) + "|" + root.creationDate, root);
  let captured = "";
  let observedRole = "";
  await expect(
    nativeListenersReady(launch, async (script, timeout, context) => {
      captured = script;
      observedRole = context?.role ?? "";
      expect(timeout).toBe(5000);
      return "PROCESS|4242|" + root.creationDate + "\n";
    }),
  ).resolves.toBe(false);
  expect(observedRole).toBe("readiness");
  expect(captured.match(/\[WindowsTcpListeners\]::Read/g)).toHaveLength(1);
  expect(captured.match(/Get-NetTCPConnection/g)).toHaveLength(1);
  expect(captured.match(/Get-CimInstance/g)).toHaveLength(2);
  for (const stage of ["listeners", "processes", "tree", "recheck", "format"])
    for (const boundary of ["begin", "end"])
      expect(captured).toContain("|" + stage + "|" + boundary + "|");
});

it("retains false root kill and sanitized error observations without adding quiescence on fallback", async () => {
  const launch = fakeLaunch();
  launch.rootProcessIdentity = {
    pid: 4242,
    creationDate: "2026-10-29T18:12:46.3273530Z",
  };
  launch.ownedProcesses.set("root", launch.rootProcessIdentity);
  launch.process.kill = vi.fn(() => {
    launch.spawnError = Object.assign(new Error("SECRET access detail"), {
      code: "EPERM",
    });
    return false;
  });
  const killer = new EventEmitter() as ChildProcess;
  const confirm = vi.fn(async () => true);
  let evidence = "";
  const dispose = cleanupLaunch(launch, {
    stopProcessTree: (owned) =>
      stopProcessTree(owned, {
        platform: "win32",
        snapshotOwnedProcessTree: async () => undefined,
        terminateValidatedTrackedProcesses: async () => undefined,
        waitForTrackedProcessTreeToQuiesce: confirm,
        spawnTaskkill: (() => killer) as unknown as typeof spawn,
      }),
    removeOwnedProfile: vi.fn(),
    writeEvidence: async () => {
      evidence = serializeNativeEvidence(launch);
    },
  });
  await Promise.resolve();
  await Promise.resolve();
  killer.emit("exit", 128);
  await expect(dispose).rejects.toThrow("taskkill exited with code 128");
  expect(confirm).not.toHaveBeenCalled();
  const data = JSON.parse(evidence);
  expect(data.rootKill).toEqual({ result: false });
  expect(data.cuts[1].root.error).toEqual({
    errorClass: "Error",
    errorCode: "EPERM",
  });
  expect(evidence).not.toContain("SECRET");
});

it("preserves marker-like continuations inside a long non-marker error line", async () => {
  const launch = fakeLaunch();
  const child = new EventEmitter() as ChildProcess;
  child.stdout = new EventEmitter() as unknown as ChildProcess["stdout"];
  child.stderr = new EventEmitter() as unknown as ChildProcess["stderr"];
  child.kill = vi.fn(() => false);
  const promise = runPowerShell("", 5000, {
    launch,
    role: "readiness",
    spawnQuery: (() => child) as unknown as typeof spawn,
  });
  const original = "x".repeat(300) + "KIKI_QUERY_V1|1|entry|end|3\n";
  child.stderr?.emit("data", Buffer.from("x".repeat(300)));
  child.stderr?.emit("data", Buffer.from("KIKI_QUERY_V1|1|entry|end|3\n"));
  child.emit("close", 1);
  await expect(promise).rejects.toThrow(original.trim());
  expect(
    launch.measurement?.queries.readiness?.last.events.some(
      (event) => event.kind === "marker",
    ),
  ).toBe(false);
});

it("records monotonic parent timings separately from script elapsed time", async () => {
  const launch = fakeLaunch();
  const child = new EventEmitter() as ChildProcess;
  Object.defineProperty(child, "pid", { value: 50000 });
  child.stdout = new EventEmitter() as unknown as ChildProcess["stdout"];
  child.stderr = new EventEmitter() as unknown as ChildProcess["stderr"];
  child.kill = vi.fn(() => false);
  let clock = 100;
  const result = runPowerShell("", 5000, {
    launch,
    role: "readiness",
    now: () => clock,
    spawnQuery: (() => child) as unknown as typeof spawn,
  });
  clock = 105;
  child.emit("spawn");
  clock = 110;
  child.stderr?.emit("data", Buffer.from("KIKI_QUERY_V1|1|entry|begin|0\n"));
  clock = 150;
  child.emit("exit", 0, null);
  clock = 175;
  child.emit("close", 0, null);
  await result;
  const record = launch.measurement?.queries.readiness?.last;
  expect(record?.invokedAtMs).toBe(100);
  expect(record?.events.map((event) => event.atMs)).toEqual([0, 5, 10, 50, 75]);
  expect(record?.events[1].pid).toBe(50000);
  expect(record?.events[2].scriptMs).toBe(0);
});

it.runIf(process.platform === "win32").each([false, true])(
  "preserves PowerShell failure status after terminal timing markers (stage=%s)",
  async (withStage) => {
    let terminalMarker = "";
    if (withStage) {
      const owned = fakeLaunch();
      const root = { pid: 4242, creationDate: "2026-10-29T18:12:46.3273530Z" };
      owned.rootProcessIdentity = root;
      owned.ownedProcesses.set(
        String(root.pid) + "|" + root.creationDate,
        root,
      );
      await nativeListenersReady(owned, async (script) => {
        terminalMarker =
          "; " + script.slice(script.lastIndexOf("$kikiQueryCommandStatus"));
        return "PROCESS|4242|" + root.creationDate + "\n";
      });
      expect(terminalMarker).toContain("|format|end|");
    }
    const child = new EventEmitter() as ChildProcess;
    child.stdout = new EventEmitter() as unknown as ChildProcess["stdout"];
    child.stderr = new EventEmitter() as unknown as ChildProcess["stderr"];
    child.kill = vi.fn(() => false);
    const spawnQuery = vi.fn(() => child) as unknown as typeof spawn;
    const result = runPowerShell(
      "Write-Error 'expected-status' -ErrorAction Continue" + terminalMarker,
      5000,
      { launch: fakeLaunch(), role: "readiness", spawnQuery },
    );
    const rejection = expect(result).rejects.toThrow("expected-status");
    let status = 0,
      stdout = "",
      stderr = "";
    try {
      stdout = execFileSync(
        "powershell.exe",
        vi.mocked(spawnQuery).mock.calls[0][1] as string[],
        { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] },
      );
    } catch (error) {
      const failure = error as {
        status: number;
        stdout: string;
        stderr: string;
      };
      status = failure.status;
      stdout = failure.stdout;
      stderr = failure.stderr;
    }
    child.stdout?.emit("data", Buffer.from(stdout));
    child.stderr?.emit("data", Buffer.from(stderr));
    child.emit("close", status);
    await rejection;
  },
);

describe("startup polling budget", () => {
  let clock = 0;
  const root = { pid: 4242, creationDate: "2026-10-29T18:12:46.3273530Z" };
  const pollingBudget = Number(process.env.E2E_CDP_TIMEOUT_MS ?? "90000");
  function ownedLaunch(): TauriLaunch {
    const launch = fakeLaunch();
    launch.rootProcessIdentity = root;
    launch.ownedProcesses.set("4242|" + root.creationDate, root);
    return launch;
  }
  function child(): ChildProcess {
    const result = new EventEmitter() as ChildProcess;
    result.stdout = new EventEmitter() as unknown as ChildProcess["stdout"];
    result.stderr = new EventEmitter() as unknown as ChildProcess["stderr"];
    result.kill = vi.fn(() => true);
    return result;
  }
  function fakeQuery(queryChild: ChildProcess): typeof runPowerShell {
    return (script, timeout, context) => {
      if (!context) throw new Error("fixture query context missing");
      return runPowerShell(script, timeout, {
        ...context,
        spawnQuery: (() => queryChild) as typeof spawn,
      });
    };
  }
  function rows(ports = [31000, 31001, 31002]): string {
    return [
      "PROCESS|4242|" + root.creationDate,
      ...ports.map((port) => "OWNED|" + port + "|4242|" + root.creationDate),
      'DIAGNOSTIC|{"complete":true,"webviews":[],"webviewsTruncated":false}',
    ].join("\n");
  }
  async function advance(ms: number) {
    clock += ms;
    await vi.advanceTimersByTimeAsync(ms);
  }
  beforeEach(() => {
    clock = 0;
    vi.useFakeTimers();
    vi.spyOn(performance, "now").mockImplementation(() => clock);
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
    vi.unstubAllEnvs();
    vi.restoreAllMocks();
  });
  it("accepts a valid seven-second startup query while preserving standalone five seconds", async () => {
    for (const startup of [true, false]) {
      const launch = ownedLaunch(),
        queryChild = child();
      const promise = nativeListenersReady(
        launch,
        fakeQuery(queryChild),
        "all",
        startup ? clock + 20000 : undefined,
      );
      const outcome = startup
        ? expect(promise).resolves.toBe(true)
        : expect(promise).rejects.toThrow("timed out after 5000ms");
      await advance(startup ? 7000 : 5000);
      queryChild.stdout?.emit("data", Buffer.from(rows()));
      queryChild.emit("close", 0);
      await outcome;
      expect(queryChild.kill).toHaveBeenCalledTimes(startup ? 0 : 1);
    }
  });
  it.each([
    10000, 2300,
  ])("rejects a query exceeding its %ims cap without retry", async (remaining) => {
    const launch = ownedLaunch(),
      queryChild = child(),
      spawnQuery = vi.fn(() => queryChild);
    const promise = nativeListenersReady(
      launch,
      (script, timeout, context) => {
        if (!context) throw new Error("fixture query context missing");
        return runPowerShell(script, timeout, { ...context, spawnQuery });
      },
      "all",
      clock + remaining,
    );
    const outcome = expect(promise).rejects.toThrow(
      "timed out after " + remaining + "ms",
    );
    await advance(remaining);
    await outcome;
    expect(spawnQuery).toHaveBeenCalledOnce();
    expect(queryChild.kill).toHaveBeenCalledOnce();
    queryChild.emit("close", 0);
  });
  it("recaps at timer setup and starts no child if preparation depletes the deadline", async () => {
    for (const spent of [500, 2000]) {
      const launch = ownedLaunch(),
        queryChild = child(),
        spawnQuery = vi.fn(() => queryChild);
      let reads = 0;
      const promise = runPowerShell("", 10000, {
        launch,
        role: "readiness",
        spawnQuery,
        startupDeadline: 2000,
        now: () => (++reads >= 3 ? spent : 0),
      });
      const outcome = expect(promise).rejects.toThrow(
        spent === 2000 ? "polling deadline expired" : "timed out after 1500ms",
      );
      if (spent < 2000) await vi.advanceTimersByTimeAsync(1500);
      await outcome;
      expect(spawnQuery).toHaveBeenCalledTimes(spent === 2000 ? 0 : 1);
      queryChild.emit("close", 0);
    }
  });
  it.each([
    0, -1,
  ])("does not invoke readiness with depleted budget (%ims)", async (remaining) => {
    const query = vi.fn(async () => rows());
    await expect(
      nativeListenersReady(ownedLaunch(), query, "all", clock + remaining),
    ).rejects.toThrow("polling deadline expired");
    expect(query).not.toHaveBeenCalled();
  });
  it("rejects late successful close even before the timeout callback runs", async () => {
    const launch = ownedLaunch(),
      queryChild = child();
    const promise = nativeListenersReady(
      launch,
      fakeQuery(queryChild),
      "all",
      1000,
    );
    const outcome = expect(promise).rejects.toThrow("polling deadline expired");
    clock = 1000;
    queryChild.stdout?.emit("data", Buffer.from(rows()));
    queryChild.emit("close", 0);
    await outcome;
    expect(queryChild.kill).not.toHaveBeenCalled();
    expect(launch.readinessObservation?.listenerQuery).toBe("failed");
  });
  it("keeps provider failures unknown and foreign ownership fatal with startup budget", async () => {
    const launch = ownedLaunch();
    const unknown = rows()
      .replace('"complete":true', '"complete":false')
      .split("\n")
      .filter((line) => !line.startsWith("OWNED|31001|"))
      .join("\n");
    await expect(
      nativeListenersReady(launch, async () => unknown, "all", 10000),
    ).resolves.toBe(false);
    expect(launch.readinessObservation?.listeners.cdp.state).toBe("unknown");
    await expect(
      nativeListenersReady(
        launch,
        async () => rows().replace("OWNED|31001", "FOREIGN|31001"),
        "all",
        10000,
      ),
    ).rejects.toThrow("captured owned");
    await expect(
      nativeListenersReady(
        launch,
        async () => {
          throw new Error("provider denied");
        },
        "all",
        10000,
      ),
    ).rejects.toThrow("provider denied");
    expect(launch.readinessObservation?.listenerQuery).toBe("failed");
  });
  function setupHarness(
    options: {
      delay?: number;
      output?: (index: number, ports: number[] | undefined) => string;
      beforeQuery?: (index: number) => void;
      holdQuery?: (
        index: number,
        complete: (error?: string) => void,
      ) => boolean;
      phase?: (phase: string) => void;
      dispose?: () => Promise<void>;
    } = {},
  ) {
    const launch = ownedLaunch();
    const phases: string[] = [],
      queries: string[] = [],
      messages: unknown[] = [];
    launch.process.send = vi.fn((message, callback) => {
      messages.push(message);
      (callback as (error: Error | null) => void)(null);
      return true;
    }) as typeof launch.process.send;
    if (!launch.endpoints) throw new Error("fixture endpoints unavailable");
    launch.endpoints.release = vi.fn(async () => undefined);
    const dispose = vi.fn(options.dispose ?? (async () => undefined));
    const lifecycle = createNativeLifecycle({
      allocate: async () => launch,
      launch: async () => launch,
      disposeResources: async () => undefined,
      disposeLaunch: dispose,
    });
    const recordPhase = async (_launch: unknown, phase: string) => {
      phases.push(phase);
      options.phase?.(phase);
    };
    const spawnQuery = ((_exe: string, args: string[]) => {
      const script = (args as string[])[3];
      queries.push(script);
      options.beforeQuery?.(queries.length);
      const queryChild = child();
      const ports = /\$ports = @\(([^)]+)\)/
        .exec(script)?.[1]
        .split(",")
        .map(Number);
      const close = (error?: string) => {
        if (error) queryChild.stderr?.emit("data", Buffer.from(error));
        else
          queryChild.stdout?.emit(
            "data",
            Buffer.from(options.output?.(queries.length, ports) ?? rows(ports)),
          );
        queryChild.emit("close", error ? 1 : 0);
      };
      if (options.holdQuery?.(queries.length, close)) return queryChild;
      if (options.delay) setTimeout(close, options.delay);
      else queueMicrotask(close);
      return queryChild;
    }) as typeof spawn;
    const query: typeof runPowerShell = (script, timeout, context) => {
      if (!context) throw new Error("fixture query context missing");
      return runPowerShell(script, timeout, { ...context, spawnQuery });
    };
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    vi.stubEnv("CDP_ENDPOINT_URL", "http://127.0.0.1:31001");
    vi.stubEnv("KIKI_E2E_INJECT_FAILURE", "");
    const fetch = vi.fn(async () => ({ ok: true, status: 200 }));
    vi.stubGlobal("fetch", fetch);
    return {
      launch,
      lifecycle,
      queries,
      phases,
      messages,
      dispose,
      fetch,
      query,
      recordPhase,
    };
  }
  it.runIf(process.platform === "win32").each(["frontend", "all"] as const)(
    "does not cross the %s admission boundary on incomplete owned rows",
    async (phase) => {
      const h = setupHarness({
        output: (_index, ports) =>
          rows(ports).replace(
            '"complete":true',
            phase === "frontend" || ports?.length === 3
              ? '"complete":false'
              : '"complete":true',
          ),
      });
      const setup = runNativeSetup(h.lifecycle, h.query, h.recordPhase);
      const outcome = setup.catch((error: unknown) => error);
      try {
        await advance(0);
        expect(h.messages).toHaveLength(phase === "frontend" ? 1 : 2);
        expect(h.fetch).not.toHaveBeenCalled();
        expect(h.phases).not.toContain("ready");
        if (phase === "frontend") {
          expect(h.launch.endpoints?.release).toHaveBeenCalledExactlyOnceWith([
            31000, 31002,
          ]);
        }
      } finally {
        const teardown = teardownNativeLifecycle(h.lifecycle, setup);
        await advance(1000);
        await teardown;
      }
      expect(await outcome).toMatchObject({
        message: expect.stringContaining("cancelled"),
      });
      expect(h.dispose).toHaveBeenCalledOnce();
    },
  );

  it.runIf(process.platform === "win32")(
    "joins a generated producer failure before owned setup cleanup and preserves its error",
    async () => {
      vi.useRealTimers();
      const h = setupHarness({
        dispose: async () => {
          expect(
            h.launch.measurement?.queries.readiness?.last?.events.some(
              (event) => event.kind === "close",
            ),
          ).toBe(true);
        },
      });
      const producer = syntheticListenerQuery(
        h.launch,
        "CimJob_AccessDenied",
        "ObjectNotFound",
      );
      let failure: unknown;
      const query: typeof runPowerShell = async (...args) => {
        try {
          return await producer(...args);
        } catch (error) {
          failure = error;
          throw error;
        }
      };
      const setup = runNativeSetup(h.lifecycle, query, h.recordPhase);
      const outcome = await setup.catch((error: unknown) => error);
      expect(outcome).toBe(failure);
      expect(outcome).toMatchObject({
        message: expect.stringContaining("CimJob_AccessDenied"),
      });
      expect(
        h.launch.measurement?.queries.readiness?.last?.events.some(
          (event) => event.kind === "close",
        ),
      ).toBe(true);
      expect(h.dispose).toHaveBeenCalledOnce();
      expect(h.messages).toHaveLength(1);
      expect(h.fetch).not.toHaveBeenCalled();
      await teardownNativeLifecycle(h.lifecycle, setup);
      expect(h.dispose).toHaveBeenCalledOnce();
    },
  );

  describe("teardown readiness join", () => {
    it.runIf(process.platform === "win32")(
      "cleans a completed ready setup exactly once",
      async () => {
        const h = setupHarness();
        const setup = runNativeSetup(h.lifecycle, h.query, h.recordPhase);
        await setup;
        expect(h.phases.at(-1)).toBe("ready");
        await Promise.all([
          teardownNativeLifecycle(h.lifecycle, setup),
          teardownNativeLifecycle(h.lifecycle, setup),
        ]);
        expect(h.lifecycle.cancelled).toBe(true);
        expect(h.dispose).toHaveBeenCalledOnce();
        expect(h.queries).toHaveLength(2);
      },
    );
    it.runIf(process.platform === "win32").each([1, 2])(
      "settles query %i before disposal and evidence retention",
      async (heldQuery) => {
        let complete!: (error?: string) => void;
        const retained: string[] = [];
        const remove = vi.fn(async () => undefined);
        const stop = vi.fn(async () => ({ stopped: true }));
        const h = setupHarness({
          holdQuery: (index, close) => {
            if (index !== heldQuery) return false;
            complete = close;
            return true;
          },
          dispose: () =>
            cleanupLaunch(h.launch, {
              stopProcessTree: stop,
              removeOwnedProfile: remove,
              writeEvidence: async () => {
                retained.push(serializeNativeEvidence(h.launch));
              },
            }),
        });
        const setup = runNativeSetup(h.lifecycle, h.query, h.recordPhase);
        const outcome = setup.catch((error: unknown) => error);
        await vi.advanceTimersByTimeAsync(0);
        expect(complete).toBeTypeOf("function");
        const teardown = teardownNativeLifecycle(h.lifecycle, setup);
        const repeated = teardownNativeLifecycle(h.lifecycle, setup);
        await vi.advanceTimersByTimeAsync(0);
        expect(h.lifecycle.cancelled).toBe(true);
        expect(stop).not.toHaveBeenCalled();
        expect(remove).not.toHaveBeenCalled();
        expect(retained).toEqual([]);
        complete();
        expect(await outcome).toMatchObject({
          message: expect.stringMatching(/^Native startup cancelled\n/),
        });
        await Promise.all([teardown, repeated]);
        expect(stop).toHaveBeenCalledOnce();
        expect(remove).toHaveBeenCalledOnce();
        expect(retained).toHaveLength(1);
        const evidence = JSON.parse(retained[0]);
        expect(evidence.cleanup).toBe("completed");
        expect(
          evidence.queries.find((q: { role: string }) => q.role === "readiness")
            .last.state,
        ).toBe("completed");
        expect(h.queries).toHaveLength(heldQuery);
        expect(h.messages).toHaveLength(heldQuery);
        expect(h.fetch).not.toHaveBeenCalled();
      },
    );

    it.runIf(process.platform === "win32").each(["before", "after"])(
      "preserves a query rejection %s cancellation",
      async (timing) => {
        let complete!: (error?: string) => void;
        const h = setupHarness({
          holdQuery: (_index, close) => {
            complete = close;
            return true;
          },
        });
        const setup = runNativeSetup(h.lifecycle, h.query, h.recordPhase);
        const outcome = setup.catch((error: unknown) => error);
        await vi.advanceTimersByTimeAsync(0);
        if (timing === "before") {
          complete("provider denied");
          await outcome;
        }
        const teardown = teardownNativeLifecycle(h.lifecycle, setup);
        if (timing === "after") complete("provider denied");
        expect(await outcome).toMatchObject({ message: "provider denied" });
        await teardown;
        expect(h.dispose).toHaveBeenCalledOnce();
        expect(h.launch.readinessObservation?.listenerQuery).toBe("failed");
        expect(h.queries).toHaveLength(1);
        expect(h.fetch).not.toHaveBeenCalled();
      },
    );

    it.runIf(process.platform === "win32").each(["shutdown", "removal"])(
      "still fails strict %s cleanup after joining the query",
      async (failure) => {
        let complete!: (error?: string) => void;
        let evidence = "";
        const remove = vi.fn(async () => {
          if (failure === "removal") throw new Error("removal denied");
        });
        const h = setupHarness({
          holdQuery: (_index, close) => {
            complete = close;
            return true;
          },
          dispose: () =>
            cleanupLaunch(h.launch, {
              stopProcessTree: async () => ({
                stopped: failure !== "shutdown",
              }),
              removeOwnedProfile: remove,
              writeEvidence: async () => {
                evidence = serializeNativeEvidence(h.launch);
              },
            }),
        });
        const setup = runNativeSetup(h.lifecycle, h.query, h.recordPhase);
        const setupResult = setup.catch((error: unknown) => error);
        await vi.advanceTimersByTimeAsync(0);
        const teardown = teardownNativeLifecycle(h.lifecycle, setup);
        const teardownResult = teardown.catch((error: unknown) => error);
        complete();
        expect(await setupResult).toMatchObject({
          message: expect.stringContaining("cleanup failed"),
        });
        expect(await teardownResult).toBe(await setupResult);
        expect(h.dispose).toHaveBeenCalledOnce();
        expect(remove).toHaveBeenCalledTimes(failure === "shutdown" ? 0 : 1);
        expect(JSON.parse(evidence).cleanup).toBe("failed");
      },
    );
  });

  it.runIf(process.platform === "win32")(
    "uses the deadline at both startup sites and allows seven seconds per valid query",
    async () => {
      const h = setupHarness({ delay: 7000 });
      const promise = runNativeSetup(h.lifecycle, h.query, h.recordPhase);
      await vi.advanceTimersByTimeAsync(0);
      await advance(7000);
      await advance(7000);
      await expect(promise).resolves.toBeUndefined();
      expect(h.queries).toHaveLength(2);
      expect(h.fetch).toHaveBeenCalledOnce();
      expect(h.phases.at(-1)).toBe("ready");
      expect(h.dispose).not.toHaveBeenCalled();
    },
  );
  it
    .runIf(process.platform === "win32")
    .each(["root-owned", "application-starting", "ready"])(
    "stops after cancellation at %s and joins cleanup",
    async (cancelPhase) => {
      const disposed = deferred<void>();
      let lifecycle: ReturnType<typeof createNativeLifecycle>;
      const h = setupHarness({
        phase: (phase) => {
          if (phase === cancelPhase) void lifecycle.cleanup();
        },
        dispose: () => disposed.promise,
      });
      lifecycle = h.lifecycle;
      const promise = runNativeSetup(lifecycle, h.query, h.recordPhase);
      const outcome = expect(promise).rejects.toThrow("cancelled");
      await vi.advanceTimersByTimeAsync(0);
      let finished = false;
      void promise
        .finally(() => {
          finished = true;
        })
        .catch(() => undefined);
      expect(finished).toBe(false);
      disposed.resolve();
      await outcome;
      expect(h.dispose).toHaveBeenCalledOnce();
      expect(h.queries).toHaveLength(
        cancelPhase === "root-owned"
          ? 0
          : cancelPhase === "application-starting"
            ? 1
            : 2,
      );
      if (cancelPhase !== "ready") expect(h.fetch).not.toHaveBeenCalled();
    },
  );
  it
    .runIf(process.platform === "win32")
    .each(["application-starting", "ready"])(
    "rejects expiry at %s without later work or success",
    async (expiryPhase) => {
      const h = setupHarness({
        phase: (phase) => {
          if (phase === expiryPhase) clock = pollingBudget;
        },
      });
      const promise = runNativeSetup(h.lifecycle, h.query, h.recordPhase);
      const outcome = expect(promise).rejects.toThrow("CDP endpoint not ready");
      await vi.advanceTimersByTimeAsync(0);
      await outcome;
      expect(h.queries).toHaveLength(
        expiryPhase === "application-starting" ? 1 : 2,
      );
      expect(h.fetch).toHaveBeenCalledTimes(expiryPhase === "ready" ? 1 : 0);
      expect(h.dispose).toHaveBeenCalledOnce();
    },
  );
  it.runIf(process.platform === "win32")(
    "caps CDP by remaining budget and rejects late HTTP success",
    async () => {
      const h = setupHarness({
        beforeQuery: (index) => {
          if (index === 2) clock = pollingBudget - 750;
        },
      });
      const abort = vi.spyOn(AbortSignal, "timeout");
      h.fetch.mockImplementation(async () => {
        clock = pollingBudget;
        return { ok: true, status: 200 };
      });
      const promise = runNativeSetup(h.lifecycle, h.query, h.recordPhase);
      const outcome = expect(promise).rejects.toThrow("CDP endpoint not ready");
      await vi.advanceTimersByTimeAsync(0);
      await outcome;
      expect(abort).toHaveBeenCalledWith(750);
      expect(h.phases).not.toContain("ready");
      expect(h.dispose).toHaveBeenCalledOnce();
    },
  );
  it.runIf(process.platform === "win32")(
    "caps polling sleep and starts no later query after depletion",
    async () => {
      const h = setupHarness();
      const timers = vi.spyOn(globalThis, "setTimeout");
      h.fetch.mockImplementation(async () => {
        clock = pollingBudget - 400;
        return { ok: false, status: 503 };
      });
      const promise = runNativeSetup(h.lifecycle, h.query, h.recordPhase);
      const outcome = expect(promise).rejects.toThrow("CDP endpoint not ready");
      await vi.advanceTimersByTimeAsync(0);
      expect(timers.mock.calls.some((call) => call[1] === 400)).toBe(true);
      await advance(400);
      await outcome;
      expect(h.queries).toHaveLength(2);
      expect(h.fetch).toHaveBeenCalledOnce();
      expect(h.dispose).toHaveBeenCalledOnce();
    },
  );
  it.each([
    "ownership",
    "confirmation",
    "termination",
  ] as const)("retains the default five-second %s query cap", async (role) => {
    const queryChild = child(),
      spawnQuery = vi.fn(() => queryChild);
    const promise = runPowerShell("", undefined, {
      launch: ownedLaunch(),
      role,
      spawnQuery,
    });
    const outcome = expect(promise).rejects.toThrow("timed out after 5000ms");
    await advance(5000);
    await outcome;
    expect(queryChild.kill).toHaveBeenCalledOnce();
    queryChild.emit("close", 0);
  });
  it.runIf(process.platform === "win32").each([1, 2])(
    "starts no downstream operation when query %i returns after deadline",
    async (expiredQuery) => {
      const h = setupHarness({
        beforeQuery: (index) => {
          if (index === expiredQuery) clock = pollingBudget;
        },
      });
      const promise = runNativeSetup(h.lifecycle, h.query, h.recordPhase);
      const outcome = expect(promise).rejects.toThrow(
        "polling deadline expired",
      );
      await vi.advanceTimersByTimeAsync(0);
      await outcome;
      expect(h.queries).toHaveLength(expiredQuery);
      expect(h.fetch).not.toHaveBeenCalled();
      expect(h.messages).toHaveLength(expiredQuery);
      expect(h.dispose).toHaveBeenCalledOnce();
    },
  );
  it.runIf(process.platform === "win32")(
    "does not reset the absolute deadline for the second query",
    async () => {
      const h = setupHarness({
        phase: (phase) => {
          if (phase === "application-starting") clock = pollingBudget - 1500;
        },
      });
      const timers = vi.spyOn(globalThis, "setTimeout");
      await runNativeSetup(h.lifecycle, h.query, h.recordPhase);
      // First timer was capped before second-query preparation; the second cap
      // uses the original absolute deadline and does not restart the budget.
      const queryTimers = timers.mock.calls.filter((call) => call[1] === 10000);
      expect(queryTimers).toHaveLength(1);
      expect(timers.mock.calls.some((call) => call[1] === 1500)).toBe(true);
      expect(h.queries).toHaveLength(2);
      expect(h.fetch).toHaveBeenCalledOnce();
    },
  );
  it.runIf(process.platform === "win32").each(["release", "grant"])(
    "rechecks expiry after the awaited application %s",
    async (boundary) => {
      const h = setupHarness();
      if (boundary === "release") {
        if (!h.launch.endpoints)
          throw new Error("fixture endpoints unavailable");
        h.launch.endpoints.release = async (ports) => {
          if (ports === undefined) clock = pollingBudget;
        };
      } else {
        h.launch.process.send = vi.fn((message, callback) => {
          h.messages.push(message);
          if ((message as { type: string }).type === "start-application")
            clock = pollingBudget;
          (callback as (error: Error | null) => void)(null);
          return true;
        }) as typeof h.launch.process.send;
      }
      const promise = runNativeSetup(h.lifecycle, h.query, h.recordPhase);
      const outcome = expect(promise).rejects.toThrow("CDP endpoint not ready");
      await vi.advanceTimersByTimeAsync(0);
      await outcome;
      expect(h.queries).toHaveLength(1);
      expect(h.messages).toHaveLength(boundary === "release" ? 1 : 2);
      expect(h.phases).not.toContain("application-starting");
      expect(h.fetch).not.toHaveBeenCalled();
      expect(h.dispose).toHaveBeenCalledOnce();
    },
  );
});

describe("last completed readiness evidence", () => {
  let clock = 0;
  const root = { pid: 4242, creationDate: "2026-10-29T18:12:46.3273530Z" };
  function ownedLaunch(): TauriLaunch {
    const launch = fakeLaunch();
    launch.rootProcessIdentity = root;
    launch.ownedProcesses.set("4242|" + root.creationDate, root);
    return launch;
  }
  function child(): ChildProcess {
    const value = new EventEmitter() as ChildProcess;
    value.stdout = new EventEmitter() as unknown as ChildProcess["stdout"];
    value.stderr = new EventEmitter() as unknown as ChildProcess["stderr"];
    value.kill = vi.fn(() => true);
    return value;
  }
  function output(ports: number[], complete = true, browsers = 0): string {
    const webviews = Array.from({ length: browsers }, (_, index) => ({
      pid: 5000 + index,
      parentPid: root.pid,
      creationDate: root.creationDate,
      name: "msedgewebview2.exe",
      argumentsAvailable: true,
      remotePorts: [31001, 31003, 31004, 31005, 31006],
      processType: "browser",
      profileMatch: "match",
      rawCommandLine: "SECRET",
      profilePath: "SECRET",
    }));
    return [
      "PROCESS|4242|" + root.creationDate,
      ...webviews.map(
        (view) => "PROCESS|" + view.pid + "|" + view.creationDate,
      ),
      ...ports.map((port) => "OWNED|" + port + "|4242|" + root.creationDate),
      "DIAGNOSTIC|" +
        JSON.stringify({
          complete,
          webviews,
          webviewsTruncated: false,
          rawCommandLine: "SECRET",
        }),
    ].join("\n");
  }
  function completedQuery(text: string): typeof runPowerShell {
    return (script, timeout, context) => {
      if (!context) throw new Error("fixture context missing");
      const queryChild = child();
      const promise = runPowerShell(script, timeout, {
        ...context,
        spawnQuery: (() => queryChild) as typeof spawn,
      });
      queueMicrotask(() => {
        clock += 20;
        queryChild.stdout?.emit("data", Buffer.from(text));
        queryChild.emit("close", 0);
      });
      return promise;
    };
  }
  beforeEach(() => {
    clock = 0;
    vi.useFakeTimers();
    vi.spyOn(performance, "now").mockImplementation(() => clock);
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it("preserves completed false and its original time beside a later timeout and live unknowns", async () => {
    const launch = ownedLaunch();
    await expect(
      nativeListenersReady(launch, completedQuery(output([31000, 31002]))),
    ).resolves.toBe(false);
    const previous = launch.measurement?.lastCompletedReadiness;
    expect(previous).toMatchObject({
      phase: "all",
      queryId: 1,
      observedAtMs: 20,
      ready: false,
      listenerQuery: "complete",
    });
    expect(previous?.listeners.cdp.state).toBe("absent");
    const nextChild = child();
    const timedOut: typeof runPowerShell = (script, timeout, context) => {
      if (!context) throw new Error("fixture context missing");
      return runPowerShell(script, timeout, {
        ...context,
        spawnQuery: (() => nextChild) as typeof spawn,
      });
    };
    const promise = nativeListenersReady(launch, timedOut);
    const failure = expect(promise).rejects.toThrow("timed out after 5000ms");
    clock = 5020;
    await vi.advanceTimersByTimeAsync(5000);
    await failure;
    expect(launch.readinessObservation?.listeners.cdp.state).toBe("unknown");
    expect(launch.readinessObservation?.listenerQuery).toBe("failed");
    expect(launch.measurement?.lastCompletedReadiness).toBe(previous);
    const evidence = JSON.parse(serializeNativeEvidence(launch));
    expect(evidence.lastCompletedReadiness).toMatchObject({
      queryId: 1,
      observedAtMs: 20,
      ready: false,
    });
    expect(
      evidence.queries.find((q: { role: string }) => q.role === "readiness")
        .last,
    ).toMatchObject({ id: 2, state: "timed-out" });
    nextChild.emit("close", 0);
    expect(launch.measurement?.lastCompletedReadiness).toBe(previous);
  });

  it("replaces the snapshot only after another parsed completion and distinguishes phases", async () => {
    const launch = ownedLaunch();
    await nativeListenersReady(
      launch,
      completedQuery(output([31000, 31002])),
      "all",
    );
    const first = launch.measurement?.lastCompletedReadiness;
    await expect(
      nativeListenersReady(
        launch,
        completedQuery(output([31000, 31002])),
        "frontend",
      ),
    ).resolves.toBe(true);
    const second = launch.measurement?.lastCompletedReadiness;
    expect(second).not.toBe(first);
    expect(second).toMatchObject({
      phase: "frontend",
      queryId: 2,
      observedAtMs: 40,
      ready: true,
    });
    expect(second?.listeners.cdp.state).toBe("unknown");
    expect(first?.listeners.cdp.state).toBe("absent");
  });

  it("preserves unknown provider results instead of inventing absence", async () => {
    const launch = ownedLaunch();
    await expect(
      nativeListenersReady(
        launch,
        completedQuery(output([31000, 31002], false)),
      ),
    ).resolves.toBe(false);
    expect(launch.measurement?.lastCompletedReadiness).toMatchObject({
      ready: false,
      listenerQuery: "incomplete",
    });
    expect(
      launch.measurement?.lastCompletedReadiness?.listeners.cdp.state,
    ).toBe("unknown");
  });

  it("never uses historical readiness or identities to admit a new failed or foreign observation", async () => {
    const launch = ownedLaunch();
    await expect(
      nativeListenersReady(
        launch,
        completedQuery(output([31000, 31001, 31002])),
      ),
    ).resolves.toBe(true);
    const historical = launch.measurement?.lastCompletedReadiness;
    expect(historical?.listeners.frontend).not.toBe(
      launch.readinessObservation?.listeners.frontend,
    );
    await expect(
      nativeListenersReady(launch, completedQuery(output([31000, 31002]))),
    ).resolves.toBe(false);
    const lastFalse = launch.measurement?.lastCompletedReadiness;
    const identities = JSON.stringify([...launch.ownedProcesses]);
    await expect(
      nativeListenersReady(
        launch,
        completedQuery(
          output([31000, 31001, 31002]).replace("OWNED|31001", "FOREIGN|31001"),
        ),
      ),
    ).rejects.toThrow("captured owned");
    expect(launch.measurement?.lastCompletedReadiness).toBe(lastFalse);
    expect(historical?.ready).toBe(true);
    expect(JSON.stringify([...launch.ownedProcesses])).toBe(identities);
  });

  it("uses explicit missing metadata rather than binding a custom query to an older helper", async () => {
    const launch = ownedLaunch();
    expect(
      JSON.parse(serializeNativeEvidence(launch)).lastCompletedReadiness,
    ).toBeNull();
    await nativeListenersReady(
      launch,
      completedQuery(output([31000, 31001, 31002])),
    );
    await nativeListenersReady(launch, async () => output([31000, 31002]));
    expect(launch.measurement?.lastCompletedReadiness).toMatchObject({
      queryId: null,
      observedAtMs: null,
      ready: false,
    });
  });

  it("does not invent an observation time when bounded helper events omit close", async () => {
    const launch = ownedLaunch();
    const query: typeof runPowerShell = async (...args) => {
      const result = await completedQuery(output([31000, 31002]))(...args);
      const record = launch.measurement?.queries.readiness?.last;
      if (record) {
        record.events = record.events.filter((event) => event.kind !== "close");
        record.droppedEvents++;
      }
      return result;
    };
    await nativeListenersReady(launch, query);
    expect(launch.measurement?.lastCompletedReadiness).toMatchObject({
      queryId: 1,
      observedAtMs: null,
      ready: false,
    });
  });

  it("counts snapshot identity records in the existing aggregate cap without mutating live state", async () => {
    const launch = ownedLaunch();
    await nativeListenersReady(
      launch,
      completedQuery(output([31000, 31001, 31002], true, 12)),
    );
    const snapshot = JSON.stringify(launch.measurement?.lastCompletedReadiness);
    for (let pid = 10000; pid < 12000; pid++)
      launch.ownedProcesses.set(String(pid), {
        pid,
        creationDate: root.creationDate,
      });
    const live = JSON.stringify(launch.readinessObservation);
    const owned = JSON.stringify([...launch.ownedProcesses]);
    let text = "";
    const remove = vi.fn();
    await expect(
      cleanupLaunch(launch, {
        stopProcessTree: async () => ({
          stopped: false,
          warning: "unconfirmed",
        }),
        removeOwnedProfile: remove,
        writeEvidence: async () => {
          text = serializeNativeEvidence(launch);
        },
      }),
    ).rejects.toThrow("unconfirmed");
    const evidence = JSON.parse(text);
    const retained = evidence.lastCompletedReadiness;
    const count =
      evidence.cuts.reduce(
        (n: number, cut: { identities: unknown[] }) =>
          n + cut.identities.length,
        0,
      ) +
      Object.values(retained.listeners).reduce(
        (n: number, listener) =>
          n + (listener as { owners: unknown[] }).owners.length,
        0,
      ) +
      retained.webviews.records.length;
    expect(count).toBe(256);
    expect(Buffer.byteLength(text, "utf8")).toBeLessThanOrEqual(64 * 1024);
    expect(retained.webviews.records).toHaveLength(8);
    expect(retained.webviews.truncated).toBe(true);
    expect(retained.webviews.records[0].remotePorts).toHaveLength(4);
    expect(retained.webviews.records[0].remotePortsTruncated).toBe(true);
    expect(text).not.toContain("SECRET");
    expect(
      evidence.cuts.some((cut: { truncated: boolean }) => cut.truncated),
    ).toBe(true);
    expect(JSON.stringify(launch.readinessObservation)).toBe(live);
    expect(JSON.stringify([...launch.ownedProcesses])).toBe(owned);
    expect(JSON.stringify(launch.measurement?.lastCompletedReadiness)).toBe(
      snapshot,
    );
    expect(remove).not.toHaveBeenCalled();
  });

  it("cannot let snapshot-copy failure change readiness or expose error contents", async () => {
    const launch = ownedLaunch();
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    vi.stubGlobal("structuredClone", () => {
      throw new Error("SECRET");
    });
    await expect(
      nativeListenersReady(
        launch,
        completedQuery(output([31000, 31001, 31002])),
      ),
    ).resolves.toBe(true);
    expect(
      JSON.parse(serializeNativeEvidence(launch)).lastCompletedReadiness,
    ).toBeNull();
    expect(JSON.stringify(warn.mock.calls)).not.toContain("SECRET");
  });

  it("keeps original cleanup failure and retention when evidence writing fails with a snapshot", async () => {
    const launch = ownedLaunch();
    await nativeListenersReady(launch, completedQuery(output([31000, 31002])));
    const snapshot = JSON.stringify(launch.measurement?.lastCompletedReadiness);
    const original = new Error("original shutdown failure");
    const remove = vi.fn(),
      write = vi.fn(async () => {
        throw new Error("SECRET");
      });
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    await expect(
      cleanupLaunch(launch, {
        stopProcessTree: async () => {
          throw original;
        },
        removeOwnedProfile: remove,
        writeEvidence: write,
      }),
    ).rejects.toBe(original);
    expect(remove).not.toHaveBeenCalled();
    expect(write).toHaveBeenCalledOnce();
    expect(JSON.stringify(launch.measurement?.lastCompletedReadiness)).toBe(
      snapshot,
    );
    expect(JSON.stringify(warn.mock.calls)).not.toContain("SECRET");
  });
});

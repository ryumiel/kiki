import {
  type ChildProcess,
  execFileSync,
  type SpawnOptions,
  spawn,
} from "node:child_process";
import { EventEmitter } from "node:events";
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
import { fileURLToPath } from "node:url";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  cleanupLaunch,
  createNativeLifecycle,
  createOwnedDataDirectory,
  grantNativeStartup,
  nativeListenersReady,
  probeOwnedLaunchReadiness,
  requireAvailablePort,
  reserveNativeEndpoints,
  snapshotOwnedProcessTree,
  startTauriDev,
  startupFailure,
  stopProcessTree,
  type TauriLaunch,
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
    expect(launch.dataDir).toBe(dataDir);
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
        `PROCESS|4242|root-created\nPROCESS|4343|new-child-created\n${status}|${port}|${identity}`;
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
  "verifies a real owned listener child created after root capture",
  async () => {
    const creationDate = getCreationDate(process.pid);
    const launch = fakeLaunch({ pid: process.pid });
    launch.rootProcessIdentity = { pid: process.pid, creationDate };
    launch.ownedProcesses.set(
      `${process.pid}|${creationDate}`,
      launch.rootProcessIdentity,
    );
    const fixture = await startOwnedListenerFixture();
    try {
      launch.endpoints = fixture.endpoints;
      expect(
        [...launch.ownedProcesses.values()].some(
          (row) => row.pid === fixture.child.pid,
        ),
      ).toBe(false);
      await expect(nativeListenersReady(launch)).resolves.toBe(true);
      expect(
        [...launch.ownedProcesses.values()].some(
          (row) => row.pid === fixture.child.pid,
        ),
      ).toBe(true);
    } finally {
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
    const otherRoot = await startSleepingProcess();
    const fixture = await startOwnedListenerFixture();
    try {
      if (otherRoot.pid === undefined)
        throw new Error("Missing owned sleeping fixture PID");
      const creationDate = getCreationDate(otherRoot.pid);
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
      for (const child of [fixture.child, otherRoot])
        if (child.exitCode === null) {
          child.kill();
          await waitForExit(child);
        }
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
    ).resolves.toBe(true);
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
    "keeps real snapshot query errors unknown while treating explicit no-match as absent",
    async () => {
      for (const [id, category, state] of [
        ["CmdletizationQuery_NotFound_LocalPort", "ObjectNotFound", "absent"],
        ["CimJob_AccessDenied", "PermissionDenied", "unknown"],
      ]) {
        const launch = trackedLaunch();
        const fixture = `
$fixtureProcesses = @(
 [pscustomobject]@{ProcessId=4242;ParentProcessId=1;CreationDate=[DateTime]::Parse('2026-10-29T17:01:47.5739780Z');Name='node.exe'},
 [pscustomobject]@{ProcessId=4343;ParentProcessId=4242;CreationDate=[DateTime]::Parse('2026-10-29T17:01:48.0000000Z');Name='node.exe'}
)
function Get-CimInstance { param($ClassName,$Filter,$ErrorAction) if($Filter){$fixtureProcesses[0]}else{$fixtureProcesses} }
function Get-NetTCPConnection {
 param($LocalPort,$State,$ErrorAction,$ErrorVariable)
 Set-Variable -Scope 1 -Name $ErrorVariable -Value @([pscustomobject]@{FullyQualifiedErrorId='${id}';CategoryInfo=[pscustomobject]@{Category='${category}'}})
 foreach($p in $LocalPort){if($p -ne 31001){[pscustomobject]@{LocalPort=$p;OwningProcess=4343}}}
}
`;
        const query = async (script: string) =>
          execFileSync(
            "powershell.exe",
            ["-NoProfile", "-NonInteractive", "-Command", fixture + script],
            { encoding: "utf8", windowsHide: true },
          );
        await expect(nativeListenersReady(launch, query)).resolves.toBe(false);
        expect(launch).toHaveProperty(
          "readinessObservation.listeners.cdp.state",
          state,
        );
      }
    },
  );
});

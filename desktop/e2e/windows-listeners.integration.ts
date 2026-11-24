import { type ChildProcess, spawn } from "node:child_process";
import { once } from "node:events";
import { createInterface } from "node:readline";
import { expect, it, vi } from "vitest";
import {
  nativeListenersReady,
  requireAvailablePort,
  reserveNativeEndpoints,
  runPowerShell,
  type TauriLaunch,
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

async function getCreationDate(pid: number): Promise<string> {
  return (
    await runPowerShell(
      `$processInfo = Get-CimInstance Win32_Process -Filter 'ProcessId = ${pid}' -ErrorAction Stop; if ($null -eq $processInfo) { throw 'process not found' }; [Console]::Out.Write($processInfo.CreationDate.ToUniversalTime().ToString('o'))`,
      10_000,
    )
  ).trim();
}

async function waitForExit(child: ChildProcess): Promise<void> {
  if (child.exitCode !== null || child.signalCode !== null) {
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

async function stopFixture(child: ChildProcess): Promise<void> {
  if (child.exitCode !== null || child.signalCode !== null) return;
  if (!child.kill())
    throw new Error(`Could not terminate fixture ${child.pid}`);
  await waitForExit(child);
}

async function startOwnedListenerFixture(
  options: {
    silent?: boolean;
    timeoutMs?: number;
    onSpawn?: (child: ChildProcess) => void;
  } = {},
) {
  const endpoints = await reserveNativeEndpoints();
  await endpoints.release();
  const script =
    'const net=require("node:net");const servers=JSON.parse(process.env.OWNED_FIXTURE_PORTS).map(port=>net.createServer(socket=>socket.destroy()));Promise.all(servers.map((server,index)=>new Promise((resolve,reject)=>{server.once("error",reject);server.listen(JSON.parse(process.env.OWNED_FIXTURE_PORTS)[index],"127.0.0.1",resolve)}))).then(()=>process.send({ready:true})).catch(error=>{process.send({error:String(error)});process.exit(1)})';
  const child = spawn(
    process.execPath,
    ["-e", options.silent ? "setInterval(() => {}, 1000)" : script],
    {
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
    },
  );
  options.onSpawn?.(child);
  try {
    await new Promise<void>((resolve, reject) => {
      const done = (error?: Error) => {
        clearTimeout(timeout);
        child.off("error", onError);
        child.off("exit", onExit);
        child.off("message", onMessage);
        if (error) reject(error);
        else resolve();
      };
      const onError = (error: Error) => done(error);
      const onExit = () =>
        done(new Error("Owned listener fixture exited before readiness"));
      const onMessage = (message: unknown) => {
        if (
          typeof message === "object" &&
          message !== null &&
          "ready" in message
        )
          done();
        else done(new Error("Owned listener fixture could not bind"));
      };
      const timeout = setTimeout(
        () => done(new Error("Owned listener fixture readiness timed out")),
        options.timeoutMs ?? 10_000,
      );
      child.once("error", onError);
      child.once("exit", onExit);
      child.once("message", onMessage);
    });
    return { child, endpoints };
  } catch (error) {
    await stopFixture(child);
    throw error;
  }
}

async function readRootCreationDate(
  child: ChildProcess,
  timeoutMs = 10_000,
): Promise<string> {
  if (!child.stdout) throw new Error("Missing fixture root output");
  const lines = createInterface({ input: child.stdout });
  try {
    const [line] = await once(lines, "line", {
      signal: AbortSignal.timeout(timeoutMs),
    });
    return line as string;
  } finally {
    lines.close();
  }
}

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
    const creationDate = await getCreationDate(process.pid);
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
      await stopFixture(fixture.child);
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
      const creationDate = await readRootCreationDate(otherRoot);
      if (
        !creationDate ||
        !/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{7}Z$/.test(creationDate)
      )
        throw new Error(
          "Missing Windows creation timestamp from the fixture root",
        );
      const launch = fakeLaunch({ pid: otherRoot.pid });
      launch.process = otherRoot;
      launch.rootProcessIdentity = { pid: otherRoot.pid, creationDate };
      launch.ownedProcesses.set(
        `${otherRoot.pid}|${creationDate}`,
        launch.rootProcessIdentity,
      );
      launch.endpoints = fixture.endpoints;
      await expect(nativeListenersReady(launch)).rejects.toThrow(
        "captured owned",
      );
      await expect(
        requireAvailablePort(fixture.endpoints.cdpPort),
      ).rejects.toThrow("unoccupied endpoint");
      for (const child of [otherRoot, fixture.child]) {
        expect(child.killed).toBe(false);
        expect(child.exitCode).toBeNull();
        expect(child.signalCode).toBeNull();
        expect(child.pid).toBeDefined();
        expect(() => process.kill(child.pid as number, 0)).not.toThrow();
      }
    } finally {
      await Promise.all(children.map(stopFixture));
    }
  },
);

it.runIf(process.platform === "win32")(
  "reaps owned fixtures after silent startup",
  async () => {
    const root = spawn(
      process.execPath,
      ["-e", "setInterval(() => {}, 1000)"],
      { stdio: ["ignore", "pipe", "ignore"] },
    );
    let listener: ChildProcess | undefined;
    const started = performance.now();
    try {
      await expect(readRootCreationDate(root, 300)).rejects.toThrow();
      await expect(
        startOwnedListenerFixture({
          silent: true,
          timeoutMs: 300,
          onSpawn: (child) => {
            listener = child;
          },
        }),
      ).rejects.toThrow("readiness timed out");
    } finally {
      await stopFixture(root);
    }
    expect(performance.now() - started).toBeLessThan(10_000);
    expect(listener).toBeDefined();
    expect(listener!.exitCode !== null || listener!.signalCode !== null).toBe(
      true,
    );
    expect(root.exitCode !== null || root.signalCode !== null).toBe(true);
  },
);

it.runIf(process.platform === "win32")(
  "bounds a stalled timestamp query",
  async () => {
    await expect(runPowerShell("Start-Sleep -Seconds 60", 300)).rejects.toThrow(
      "PowerShell process query timed out after 300ms",
    );
  },
);

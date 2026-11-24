import { type ChildProcess, execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { createInterface } from "node:readline";
import { expect, it, vi } from "vitest";
import {
  nativeListenersReady,
  requireAvailablePort,
  reserveNativeEndpoints,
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

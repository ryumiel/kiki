import { type ChildProcess, spawn } from "node:child_process";
import { closeSync, existsSync, openSync, readFileSync } from "node:fs";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { afterEach, expect, it, vi } from "vitest";

type LauncherFixture = {
  child: ChildProcess;
  exited: Promise<number | null>;
  frontendStop: string;
  stderrPath: string;
};

const retirements: Array<() => Promise<void>> = [];
const directories: string[] = [];
afterEach(async () => {
  try {
    for (const retire of retirements.splice(0)) await retire();
  } finally {
    await Promise.all(
      directories.splice(0).map((path) =>
        rm(path, {
          recursive: true,
          force: true,
          maxRetries: 30,
          retryDelay: 100,
        }),
      ),
    );
  }
});

const frontendReadinessMs = 1000;

// Only advance the observer after the fixture has signalled its state.
// Real startup and retirement continue to use the wall clock.
function expiredClock() {
  const started = Date.now();
  return vi
    .fn(() => started + frontendReadinessMs + 1)
    .mockReturnValueOnce(started);
}

async function retireLauncher({
  child,
  exited,
  frontendStop,
  stderrPath,
}: LauncherFixture) {
  await writeFile(frontendStop, "");
  const didExit = () => child.exitCode !== null || child.signalCode !== null;
  if (child.pid && !didExit()) {
    // Let the launcher join a Frontend that may not have reached its first
    // diagnostic write. Preserve the stop signal until that wait settles.
    await vi.waitUntil(didExit).catch(() => {
      if (!didExit()) child.kill();
    });
  }
  await exited;
  await vi.waitUntil(() => {
    const state = frontendProcessState(readFileSync(stderrPath, "utf8"));
    return state === "exited" || state === "start unobserved";
  });
}

function frontendProcessState(stderr: string) {
  const pid = /Fake Frontend started \(pid=(\d+)\)/.exec(stderr)?.[1];
  if (!pid) return "start unobserved";
  try {
    process.kill(Number(pid), 0);
    return "running";
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ESRCH") return "exited";
    return "unavailable";
  }
}

function markerPresent(path: string) {
  try {
    return readFileSync(path, "utf8") === "started";
  } catch {
    return false;
  }
}

async function controller(
  options: {
    missing?: boolean;
    initializerExit?: number;
    frontendExitBeforeMarker?: number;
    holdFrontendMarker?: boolean;
    failFrontendMarkerWrite?: boolean;
    holdFrontendStartupLog?: boolean;
  } = {},
) {
  const directory = await mkdtemp(
    join(
      process.platform === "win32" ? process.env.APPDATA! : tmpdir(),
      "kiki-launcher-gate-",
    ),
  );
  directories.push(directory);
  const cli = join(directory, "fake-cli.cjs");
  const marker = join(directory, "started.json");
  const frontend = join(directory, "fake-vite.cjs");
  const frontendMarker = join(directory, "frontend.started");
  const frontendStop = join(directory, "frontend.stop");
  const frontendEntered = join(directory, "frontend.entered");
  const stderrPath = join(directory, "launcher.stderr");
  const initializerScript = join(directory, "initializer.cjs");
  const initializerMarker = join(directory, "initializer.json");
  const dataRoot = join(directory, "data");
  if (options.failFrontendMarkerWrite) await mkdir(frontendMarker);
  await writeFile(
    initializerScript,
    'process.on("exit",code=>require("node:fs").writeFileSync(process.env.INIT_MARKER, JSON.stringify({args:process.argv.slice(2),root:process.env.KIKI_DATA_DIR,exit:code})));process.exit(Number(process.env.INIT_EXIT));',
  );
  await writeFile(
    frontend,
    `
const fs = require("node:fs");
const announce = () => console.error("Fake Frontend started (pid=%d)", process.pid);
const stopped = () => fs.existsSync(process.env.FRONTEND_STOP) || !fs.existsSync(__filename);
process.on("exit", (code) => console.error("Fake Frontend exited (code=%d)", code));
if (${JSON.stringify(options.holdFrontendStartupLog ?? false)}) {
  fs.writeFileSync(process.env.FRONTEND_ENTERED, "");
  setInterval(() => {
    if (stopped()) {
      announce();
      process.exit(0);
    }
  }, 10);
  setTimeout(() => process.exit(1), 2000);
  return;
}
announce();
const earlyExit = ${JSON.stringify(options.frontendExitBeforeMarker ?? null)};
if (earlyExit !== null) process.exit(earlyExit);
if (stopped()) process.exit(0);
if (${JSON.stringify(options.holdFrontendMarker ?? false)}) {
  console.error("Fake Frontend marker write held by fixture");
} else {
  console.error("Fake Frontend marker write started");
  try {
    fs.writeFileSync(process.env.FRONTEND_MARKER, "started");
  } catch (error) {
    console.error("Fake Frontend marker write failed (code=%s)", error.code ?? "unknown");
    process.exit(24);
  }
  console.error("Fake Frontend marker write completed (at=%d)", Date.now());
}
setInterval(() => {
  if (stopped() || fs.existsSync(process.env.GATE_MARKER)) process.exit(0);
}, 10);
setTimeout(() => process.exit(1), 2000);
`,
  );
  await writeFile(
    cli,
    'require("node:fs").appendFileSync(process.env.GATE_MARKER, JSON.stringify({args:process.argv.slice(2),port:process.env.KIKI_E2E_FRONTEND_PORT,root:process.env.KIKI_DATA_DIR,initializerFinished:require("node:fs").existsSync(process.env.INIT_MARKER)})+"\\n")',
  );
  const config = JSON.stringify({
    build: { devUrl: "http://127.0.0.1:32123" },
  });
  // Both processes inherit this file, so a failure can read stderr without
  // waiting for a surviving process to close an inherited pipe.
  const stderrFile = openSync(stderrPath, "wx");
  let child: ChildProcess;
  try {
    child = spawn(
      process.execPath,
      [
        resolve("e2e/native-launcher.mjs"),
        cli,
        config,
        frontend,
        directory,
        options.missing
          ? join(directory, "missing-initializer")
          : process.execPath,
        initializerScript,
      ],
      {
        stdio: ["ignore", "ignore", stderrFile, "ipc"],
        env: {
          ...process.env,
          KIKI_DATA_DIR: dataRoot,
          INIT_MARKER: initializerMarker,
          INIT_EXIT: String(options.initializerExit ?? 0),
          GATE_MARKER: marker,
          FRONTEND_MARKER: frontendMarker,
          FRONTEND_STOP: frontendStop,
          FRONTEND_ENTERED: frontendEntered,
          KIKI_E2E_FRONTEND_PORT: "32123",
        },
        windowsHide: true,
        detached: true,
      },
    );
  } finally {
    closeSync(stderrFile);
  }
  let childError: Error | undefined;
  const exited = new Promise<number | null>((resolve) => {
    child.once("exit", resolve);
    child.on("error", (error) => {
      childError = error;
      if (child.pid === undefined) resolve(null);
    });
  });
  let retirement: Promise<void> | undefined;
  const retire = () =>
    (retirement ??= retireLauncher({
      child,
      exited,
      frontendStop,
      stderrPath,
    }));
  retirements.push(retire);
  // The enclosing test bounds launcher startup. The shorter deadline
  // applies only after the launcher receives the start-frontend request.
  const launcherReady = await Promise.race([
    new Promise<true>((resolve) => {
      child.on("message", (message) => {
        if (
          message &&
          typeof message === "object" &&
          "type" in message &&
          message.type === "ready"
        )
          resolve(true);
      });
    }),
    exited.then(() => false),
  ]);

  async function readinessError(
    description: string,
    reason: string,
    markerDeadline?: number,
  ) {
    const { pid, signalCode } = child;
    const spawnFailed = childError !== undefined && pid === undefined;
    const exitCode = spawnFailed ? null : child.exitCode;
    let state = "running";
    if (spawnFailed) state = "spawn failed";
    else if (exitCode !== null || signalCode !== null) state = "exited";
    const ready = launcherReady;
    const error = childError ? `\nLauncher error: ${childError.message}` : "";

    const stderr = await readFile(stderrPath, "utf8").then(
      (output) => output.trim() || "(empty)",
      (error) => `(could not read stderr: ${String(error)})`,
    );
    let markerEvidence = "";
    if (markerDeadline !== undefined) {
      const completedAt =
        /Fake Frontend marker write completed \(at=(\d+)\)/.exec(stderr)?.[1];
      const completed = completedAt
        ? Number(completedAt) <= markerDeadline
          ? "before deadline"
          : "after deadline"
        : "unrecorded";
      markerEvidence = `\nFrontend marker at snapshot: ${markerPresent(frontendMarker) ? "valid contents" : "no valid contents"}; write completion: ${completed}. Fake Frontend process: ${frontendProcessState(stderr)}.`;
    }
    return new Error(
      `Waiting for ${description}: ${reason}. ` +
        `Launcher ${state} (pid=${pid ?? "none"}, code=${exitCode}, signal=${signalCode}, ready=${ready}).` +
        `${error}${markerEvidence}\nCaptured stderr:\n${stderr}`,
    );
  }

  if (!launcherReady)
    throw await readinessError(
      "launcher IPC ready message",
      "stopped waiting early",
    );
  async function waitForFrontend(observeMarker = true, now = Date.now) {
    const deadline = now() + frontendReadinessMs;
    const result = await vi
      .waitUntil(
        () => {
          const marker = observeMarker && markerPresent(frontendMarker);
          if (now() >= deadline) return "deadline";
          if (marker) return "ready";
          if (
            childError ||
            child.exitCode !== null ||
            child.signalCode !== null
          )
            return "stopped";
        },
        { timeout: frontendReadinessMs },
      )
      .catch(() => "deadline");
    if (result === "ready") return;

    const reason =
      result === "deadline"
        ? "readiness deadline expired"
        : "stopped waiting early";
    throw await readinessError(
      `frontend marker ${frontendMarker}`,
      reason,
      deadline,
    );
  }

  return {
    child,
    exited,
    marker,
    config,
    frontendMarker,
    frontendEntered,
    initializerMarker,
    dataRoot,
    stderrPath,
    retire,
    waitForFrontend,
    async startFrontend() {
      child.send({ type: "start-frontend" });
      await waitForFrontend();
    },
    async stopFrontend() {
      await writeFile(frontendStop, "");
    },
  };
}
it("cannot create an application child before ownership grant and exits on pre-grant disconnect", async () => {
  const { child, exited, marker } = await controller();
  expect(existsSync(marker)).toBe(false);
  child.disconnect();
  expect(await exited).toBe(0);
  expect(existsSync(marker)).toBe(false);
});
it("starts exactly once after grant with selected configuration and environment", async () => {
  const {
    child,
    exited,
    marker,
    config,
    startFrontend,
    initializerMarker,
    dataRoot,
  } = await controller();
  child.send({ type: "unrecognized" });
  child.send({ type: "start-application" });
  expect(existsSync(marker)).toBe(false);
  await startFrontend();
  expect(existsSync(marker)).toBe(false);
  child.send({ type: "start-application" });
  child.send({ type: "start-application" });
  expect(await exited).toBe(0);
  expect(JSON.parse(await readFile(initializerMarker, "utf8"))).toEqual({
    args: ["--initialize-identity"],
    root: dataRoot,
    exit: 0,
  });
  const records = (await readFile(marker, "utf8"))
    .trim()
    .split("\n")
    .map((line) => JSON.parse(line));
  expect(records).toEqual([
    {
      args: ["dev", "--config", config],
      port: "32123",
      root: dataRoot,
      initializerFinished: true,
    },
  ]);
});

it("refuses the ordinary launch when identity initialization fails", async () => {
  const { child, exited, marker, startFrontend, initializerMarker } =
    await controller({ missing: true });
  await startFrontend();
  child.send({ type: "start-application" });
  expect(await exited).toBe(1);
  expect(existsSync(marker)).toBe(false);
  expect(existsSync(initializerMarker)).toBe(false);
});

it("does not start the app after an initializer exits unsuccessfully", async () => {
  const { child, exited, marker, startFrontend, initializerMarker, dataRoot } =
    await controller({ initializerExit: 17 });
  await startFrontend();
  child.send({ type: "start-application" });
  expect(await exited).toBe(1);
  expect(JSON.parse(await readFile(initializerMarker, "utf8"))).toEqual({
    args: ["--initialize-identity"],
    root: dataRoot,
    exit: 17,
  });
  expect(existsSync(marker)).toBe(false);
});

it("reports an early fake Frontend exit before its readiness marker", async () => {
  const { frontendMarker, startFrontend } = await controller({
    frontendExitBeforeMarker: 23,
  });

  const readiness = startFrontend();
  await expect(readiness).rejects.toThrow(
    `Waiting for frontend marker ${frontendMarker}: stopped waiting early. Launcher exited`,
  );
  await expect(readiness).rejects.toThrow("code=1, signal=null, ready=true");
  await expect(readiness).rejects.toThrow(/Fake Frontend started \(pid=\d+\)/);
  await expect(readiness).rejects.toThrow("Fake Frontend exited (code=23)");
  await expect(readiness).rejects.toThrow("write completion: unrecorded");
  expect(existsSync(frontendMarker)).toBe(false);
});

it("reports a held marker write and retires the fake Frontend", async () => {
  const { child, exited, stderrPath, waitForFrontend, stopFrontend } =
    await controller({ holdFrontendMarker: true });
  child.send({ type: "start-frontend" });
  const held = "Fake Frontend marker write held by fixture";
  await vi.waitUntil(() => readFileSync(stderrPath, "utf8").includes(held));

  const readiness = waitForFrontend(true, expiredClock());
  await expect(readiness).rejects.toThrow("readiness deadline expired");
  await expect(readiness).rejects.toThrow(held);
  await expect(readiness).rejects.toThrow(
    "no valid contents; write completion: unrecorded",
  );

  await stopFrontend();
  expect(await exited).toBe(1);
  expect(readFileSync(stderrPath, "utf8")).toContain(
    "Fake Frontend exited (code=0)",
  );
});

it("reports a marker write error even when its path exists", async () => {
  const { frontendMarker, startFrontend } = await controller({
    failFrontendMarkerWrite: true,
  });
  expect(existsSync(frontendMarker)).toBe(true);

  const readiness = startFrontend();
  await expect(readiness).rejects.toThrow("Fake Frontend marker write failed");
  await expect(readiness).rejects.toThrow("Fake Frontend exited (code=24)");
  await expect(readiness).rejects.toThrow("no valid contents");
});

it("reports a completed marker missed by the observer", async () => {
  const { child, exited, stderrPath, waitForFrontend, stopFrontend } =
    await controller();
  child.send({ type: "start-frontend" });
  await vi.waitUntil(() =>
    readFileSync(stderrPath, "utf8").includes("marker write completed"),
  );

  const readiness = waitForFrontend(false, expiredClock());
  await expect(readiness).rejects.toThrow("readiness deadline expired");
  await expect(readiness).rejects.toThrow(
    "valid contents; write completion: before deadline",
  );

  await stopFrontend();
  expect(await exited).toBe(1);
  expect(readFileSync(stderrPath, "utf8")).toContain(
    "Fake Frontend exited (code=0)",
  );
});

it("rejects a valid marker when the observation finishes after the cutoff", async () => {
  const { child, frontendMarker, waitForFrontend } = await controller();
  child.send({ type: "start-frontend" });
  await vi.waitUntil(() => markerPresent(frontendMarker));

  await expect(waitForFrontend(true, expiredClock())).rejects.toThrow(
    /readiness deadline expired[\s\S]*valid contents/,
  );
});

it("lets a spawned fake Frontend retire before its first startup log", async () => {
  const { child, exited, frontendEntered, stderrPath, retire } =
    await controller({ holdFrontendStartupLog: true });
  child.send({ type: "start-frontend" });
  await vi.waitUntil(() => existsSync(frontendEntered));
  expect(readFileSync(stderrPath, "utf8")).not.toContain(
    "Fake Frontend started",
  );

  await retire();

  expect(await exited).toBe(1);
  expect(readFileSync(stderrPath, "utf8")).toContain(
    "Fake Frontend exited (code=0)",
  );
});

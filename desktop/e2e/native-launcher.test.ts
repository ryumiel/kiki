import { type ChildProcess, spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { afterEach, expect, it, vi } from "vitest";

const children: ChildProcess[] = [];
const directories: string[] = [];
afterEach(async () => {
  for (const child of children.splice(0))
    if (child.exitCode === null) {
      child.kill();
      await new Promise((resolve) => child.once("exit", resolve));
    }
  await Promise.all(
    directories
      .splice(0)
      .map((path) => rm(path, { recursive: true, force: true })),
  );
});
async function controller(initializer?: string, invalidRoot = false) {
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
  await writeFile(
    frontend,
    'const fs=require("node:fs");fs.writeFileSync(process.env.FRONTEND_MARKER,"started");const timer=setInterval(()=>{if(fs.existsSync(process.env.GATE_MARKER))process.exit(0)},10);setTimeout(()=>process.exit(1),2000);',
  );
  await writeFile(
    cli,
    'require("node:fs").appendFileSync(process.env.GATE_MARKER, JSON.stringify({args:process.argv.slice(2),port:process.env.KIKI_E2E_FRONTEND_PORT})+"\\n")',
  );
  const config = JSON.stringify({
    build: { devUrl: "http://127.0.0.1:32123" },
  });
  const child = spawn(
    process.execPath,
    [
      resolve("e2e/native-launcher.mjs"),
      cli,
      config,
      frontend,
      directory,
      initializer ??
        (process.platform === "win32"
          ? resolve("../target/debug/kiki-desktop.exe")
          : "/bin/true"),
    ],
    {
      stdio: ["ignore", "ignore", "pipe", "ipc"],
      env: {
        ...process.env,
        KIKI_DATA_DIR: invalidRoot ? cli : join(directory, "data"),
        GATE_MARKER: marker,
        FRONTEND_MARKER: frontendMarker,
        KIKI_E2E_FRONTEND_PORT: "32123",
      },
      windowsHide: true,
      detached: true,
    },
  );
  children.push(child);
  const exited = new Promise<number | null>((resolve, reject) => {
    child.once("exit", resolve);
    child.once("error", reject);
  });
  await new Promise<void>((resolve, reject) => {
    child.once("message", () => resolve());
    child.once("error", reject);
  });
  return { child, exited, marker, config, frontendMarker };
}
it("cannot create an application child before ownership grant and exits on pre-grant disconnect", async () => {
  const { child, exited, marker } = await controller();
  expect(existsSync(marker)).toBe(false);
  child.disconnect();
  expect(await exited).toBe(0);
  expect(existsSync(marker)).toBe(false);
});
it("starts exactly once after grant with selected configuration and environment", async () => {
  const { child, exited, marker, config, frontendMarker } = await controller();
  child.send({ type: "unrecognized" });
  child.send({ type: "start-application" });
  expect(existsSync(marker)).toBe(false);
  child.send({ type: "start-frontend" });
  await vi.waitFor(() => expect(existsSync(frontendMarker)).toBe(true));
  expect(existsSync(marker)).toBe(false);
  child.send({ type: "start-application" });
  child.send({ type: "start-application" });
  expect(await exited).toBe(0);
  const records = (await readFile(marker, "utf8"))
    .trim()
    .split("\n")
    .map((line) => JSON.parse(line));
  expect(records).toEqual([
    { args: ["dev", "--config", config], port: "32123" },
  ]);
});

it("refuses the ordinary launch when identity initialization fails", async () => {
  const missing = join(tmpdir(), `kiki-no-initializer-${Date.now()}`);
  const { child, exited, marker, frontendMarker } = await controller(missing);
  child.send({ type: "start-frontend" });
  await vi.waitFor(() => expect(existsSync(frontendMarker)).toBe(true));
  child.send({ type: "start-application" });
  expect(await exited).toBe(1);
  expect(existsSync(marker)).toBe(false);
});

it("does not start the app after an initializer exits unsuccessfully", async () => {
  const initializer =
    process.platform === "win32"
      ? resolve("../target/debug/kiki-desktop.exe")
      : "/bin/false";
  const { child, exited, marker, frontendMarker } = await controller(
    initializer,
    true,
  );
  child.send({ type: "start-frontend" });
  await vi.waitFor(() => expect(existsSync(frontendMarker)).toBe(true));
  child.send({ type: "start-application" });
  expect(await exited).toBe(1);
  expect(existsSync(marker)).toBe(false);
});

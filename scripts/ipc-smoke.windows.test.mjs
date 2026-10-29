// Actual Windows qualification; run after building headless and Rio.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import dgram from "node:dgram";
import { once } from "node:events";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import { fileURLToPath } from "node:url";

assert.equal(process.platform, "win32", "Windows execution is required");
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const binary = path.resolve(
  process.argv[2] ?? "target/dev/debug/kiki-headless.exe",
);
fs.mkdirSync(path.join(root, "logs"), { recursive: true });
const logs = fs.mkdtempSync(path.join(root, "logs", "ipc-qualification-"));
const sentinels = [];
const powershell = process.env.KIKI_SMOKE_POWERSHELL ?? "powershell.exe";
const nodeDirectory = path.dirname(process.execPath);
const alternateNodeDirectory = path.join(logs, "alternate-node");
const pathKey =
  Object.keys(process.env).find((key) => key.toLowerCase() === "path") ??
  "PATH";
const environment = {
  ...process.env,
  [pathKey]: [
    nodeDirectory,
    alternateNodeDirectory,
    process.env[pathKey] ?? "",
  ].join(path.delimiter),
};
let traffic = 0;
const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
async function bounded(predicate, label, milliseconds = 10000) {
  const deadline = Date.now() + milliseconds;
  while (!predicate()) {
    assert(Date.now() < deadline, `${label} timeout`);
    await delay(50);
  }
}
function alive(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    if (error.code === "ESRCH") return false;
    throw error;
  }
}
async function stopped(directory) {
  const job = JSON.parse(
    fs.readFileSync(path.join(directory, "job.json"), "utf8"),
  );
  assert.equal(
    path.normalize(job.controller_executable).toLowerCase(),
    path.normalize(process.execPath).toLowerCase(),
    "controller must use the first Node executable in PATH",
  );
  const childrenPath = path.join(directory, "pids.jsonl");
  const children = fs.existsSync(childrenPath)
    ? fs
        .readFileSync(childrenPath, "utf8")
        .trim()
        .split("\n")
        .filter(Boolean)
        .map(JSON.parse)
    : [];
  const pids = [job.controller_pid, ...children.map((child) => child.pid)];
  await bounded(
    () => pids.every((pid) => !alive(pid)),
    "owned processes stopped",
  );
}
async function run(name, fault, cancel = false) {
  const directory = path.join(logs, name);
  const child = spawn(
    powershell,
    [
      "-NoProfile",
      "-NonInteractive",
      "-ExecutionPolicy",
      "Bypass",
      "-File",
      path.join(root, "scripts/run-ipc-smoke.ps1"),
      "-BinaryPath",
      binary,
      "-LogDirectory",
      directory,
      "-TimeoutSeconds",
      fault === "timeout" ? (cancel ? "30" : "2") : "15",
      "-TestFault",
      fault,
    ],
    { cwd: root, env: environment, stdio: ["ignore", "pipe", "pipe"] },
  );
  const output = fs.createWriteStream(path.join(logs, `${name}.log`), {
    flags: "wx",
  });
  child.stdout.pipe(output, { end: false });
  child.stderr.pipe(output, { end: false });
  let exited = false;
  const completion = new Promise((resolve, reject) => {
    child.once("error", reject);
    child.once("close", (code) => {
      exited = true;
      resolve(code);
    });
  });
  try {
    if (cancel) {
      await bounded(
        () => {
          assert(!exited, "wrapper exited before cancellation setup");
          return (
            fs.existsSync(path.join(directory, "endpoints.json")) &&
            fs.existsSync(path.join(directory, "pids.jsonl"))
          );
        },
        "cancellation setup",
        20000,
      );
      // Kill the owning shell, not a cooperative child: closing its unique job
      // handle must kill the controller and Core even when finally cannot run.
      child.kill("SIGKILL");
    }
    await bounded(() => exited, "wrapper completion", 35000);
    const code = await completion;
    if (name === "success") {
      assert.equal(code, 0);
      assert.equal(
        JSON.parse(fs.readFileSync(path.join(directory, "result.json"))).passed,
        true,
      );
    } else {
      assert.notEqual(code, 0);
      if (!cancel) {
        const failure = fs.readFileSync(
          path.join(directory, "failure.log"),
          "utf8",
        );
        assert.match(
          failure,
          fault === "early-exit"
            ? /core early exit/
            : /timeout|protocol failure|early exit/,
        );
      }
    }
    await stopped(directory);
    if (!cancel)
      assert.match(
        fs.readFileSync(path.join(directory, "cleanup.log"), "utf8"),
        /zero active processes/,
      );
    assert.equal(
      traffic,
      0,
      "smoke must not send traffic to default-port sentinels",
    );
    for (const sentinel of sentinels)
      assert(sentinel.address(), "sentinel must remain bound");
    console.log(
      `PASS ${name}: owned processes stopped, sentinels alive, zero traffic`,
    );
  } finally {
    if (!exited) child.kill("SIGKILL");
    output.end();
  }
}
try {
  // Two PATH entries expose real Node executables without copying binaries.
  fs.symlinkSync(nodeDirectory, alternateNodeDirectory, "junction");
  fs.mkdirSync(path.join(root, "logs"), { recursive: true });
  for (const port of [7200, 7201, 7202, 8080, 44100]) {
    const server = net.createServer((socket) => {
      traffic++;
      socket.destroy();
    });
    sentinels.push(server);
    server.listen(port, "127.0.0.1");
    await once(server, "listening"); // occupied defaults are a qualification prerequisite
  }
  for (const port of [5010, 33491, 33492, 44111]) {
    const socket = dgram.createSocket("udp4");
    sentinels.push(socket);
    socket.on("message", () => {
      traffic++;
    });
    socket.bind(port, "0.0.0.0");
    await once(socket, "listening");
  }
  await run("success", "none");
  await run("broken-handshake", "bad-token");
  await run("early-exit", "early-exit");
  await run("timeout", "timeout");
  await run("cancellation", "timeout", true);
  fs.writeFileSync(
    path.join(logs, "qualification.json"),
    JSON.stringify({
      passed: true,
      traffic,
      scenarios: 5,
      powershell,
      nodeDirectories: [nodeDirectory, alternateNodeDirectory],
    }),
  );
  console.log(`Windows IPC qualification passed: ${logs}`);
} finally {
  for (const sentinel of sentinels) {
    try {
      sentinel.close();
    } catch {
      /* a failed bind has no owned socket */
    }
  }
  if (fs.existsSync(alternateNodeDirectory))
    fs.unlinkSync(alternateNodeDirectory);
}

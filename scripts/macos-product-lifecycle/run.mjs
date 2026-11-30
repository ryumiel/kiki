import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import {
  closeSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  openSync,
  readFileSync,
  realpathSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { createServer as tcpServer } from "node:net";
import { join } from "node:path";
import { setTimeout as pause } from "node:timers/promises";

assert.equal(process.platform, "darwin");
const workspace = realpathSync(new URL("../../", import.meta.url));
assert.equal(
  process.argv.length,
  4,
  "Pass the product bin directory and an existing diagnostics parent",
);
const bins = realpathSync(process.argv[2]);
const diagnostics = mkdtempSync(
  join(realpathSync(process.argv[3]), "products-"),
);
const token = randomUUID();
const frontend = "rio_client";
const integration = "local_runtime";
const commands = new Map();
const receipts = new Map();
const children = [];
let interrupted;
const onInterrupt = (signal) => {
  interrupted ??= signal;
};
const listeners = [];
const origin = "http://localhost:1420";
const scripts = new Map([
  ["/probe.mjs", readFileSync(new URL("./probe.mjs", import.meta.url))],
  ...["core.js", "external/tslib/tslib.es6.js"].map((path) => [
    `/tauri/${path}`,
    readFileSync(join(workspace, "desktop/node_modules/@tauri-apps/api", path)),
  ]),
]);
const server = createServer(async (req, res) => {
  if (req.headers.host !== "localhost:1420") {
    res.writeHead(403).end();
    return;
  }
  const url = new URL(req.url, origin);
  if (req.method === "GET" && url.pathname === "/") {
    res.writeHead(200, {
      "Content-Type": "text/html",
      "Cache-Control": "no-store",
    });
    res.end(`<!doctype html><meta name="fixture" content="${token}">
      <title>Product lifecycle qualification</title><script type="module" src="/probe.mjs"></script>`);
  } else if (req.method === "GET" && scripts.has(url.pathname)) {
    res.writeHead(200, { "Content-Type": "text/javascript" });
    res.end(scripts.get(url.pathname));
  } else if (
    req.method === "GET" &&
    url.pathname === "/step" &&
    url.searchParams.get("token") === token
  ) {
    res.writeHead(200, {
      "Content-Type": "application/json",
      "Cache-Control": "no-store",
    });
    res.end(JSON.stringify(commands.get(url.searchParams.get("mode")) ?? null));
  } else if (
    req.method === "POST" &&
    url.pathname === "/receipt" &&
    req.headers.origin === origin
  ) {
    try {
      const chunks = [];
      let bytes = 0;
      for await (const chunk of req) {
        bytes += chunk.length;
        if (bytes > 4096) throw new Error("Oversized receipt");
        chunks.push(chunk);
      }
      const {
        token: received,
        mode,
        event,
        error,
      } = JSON.parse(Buffer.concat(chunks).toString());
      assert.equal(received, token);
      assert([frontend, integration].includes(mode));
      assert(event === "bootstrap" || commands.get(mode)?.step === event);
      receipts.set(`${mode}:${event}`, { error });
      res.end();
    } catch {
      res.writeHead(400).end();
    }
  } else {
    res.writeHead(404).end();
  }
});

function listen(instance, port, host) {
  return new Promise((done, reject) => {
    instance.once("error", reject);
    instance.listen(port, host, () => {
      instance.off("error", reject);
      listeners.push(instance);
      done(instance.address().port);
    });
  });
}

function close(instance) {
  return new Promise((done) => {
    instance.close(done);
    instance.closeAllConnections?.();
  });
}

async function until(label, test, child, cleaningUp = false) {
  const end = performance.now() + 20_000;
  while (performance.now() < end) {
    if (interrupted && !cleaningUp) throw new Error(interrupted);
    if (await test()) return;
    if (child)
      assert.equal(
        child.exit,
        undefined,
        `${label}: ${JSON.stringify(child.exit)}`,
      );
    await pause(50);
  }
  throw new Error(`Timed out waiting for ${label}; see ${diagnostics}`);
}

function launch(name, root, logName = name, overrides = {}) {
  const binary = realpathSync(join(bins, name));
  const log = join(diagnostics, `${logName}.log`);
  const fd = openSync(log, "wx", 0o600);
  const { PATH, TMPDIR } = process.env;
  const child = { binary, log, root, exit: undefined };
  try {
    child.process = spawn(binary, [], {
      cwd: workspace,
      env: {
        HOME: fixture,
        PATH,
        TMPDIR,
        KIKI_DATA_DIR: root,
        KIKI_DISABLE_JOYSTICK_LISTENER: "1",
        RUST_LOG: "info",
        ...overrides,
      },
      stdio: ["ignore", fd, fd],
    });
  } finally {
    closeSync(fd);
  }
  children.push(child);
  child.finished = new Promise((done) => {
    child.process.once("error", (error) => {
      child.exit = { error: error.message };
      done();
    });
    child.process.once("exit", (code, signal) => {
      child.exit = { code, signal };
      done();
    });
  });
  console.log(
    JSON.stringify({ event: "launch", name, root, pid: child.process.pid }),
  );
  return child;
}

async function receipt(mode, event, child) {
  const key = `${mode}:${event}`;
  await until(key, () => receipts.has(key), child);
  const { error } = receipts.get(key);
  receipts.delete(key);
  assert.equal(error, undefined, `${key}: ${error}`);
  console.log(JSON.stringify({ mode, event }));
}

async function step(mode, name, child, port) {
  commands.set(mode, { step: name, port });
  await receipt(mode, name, child);
  commands.delete(mode);
}

function requestQuit(child) {
  const result = spawnSync(
    join(diagnostics, "app-terminate"),
    [String(child.process.pid), child.binary],
    { encoding: "utf8", timeout: 8000 },
  );
  assert.equal(result.status, 0, result.stderr || String(result.error));
}

async function quit(child, cleaningUp = false) {
  requestQuit(child);
  await until("normal AppKit exit", () => child.exit, undefined, cleaningUp);
  assert.deepEqual(child.exit, { code: 0, signal: null });
}

// Darwin lsof gives a socket's device ID and the peer ID as ->0x...
// Match the Frontend observation to the accepted Integration socket by both fields.
function unixSockets(child) {
  const result = spawnSync(
    "/usr/sbin/lsof",
    ["-nP", "-a", "-p", String(child.process.pid), "-U", "-Ffdn"],
    { encoding: "utf8", timeout: 2000 },
  );
  assert.equal(result.status, 0, result.stderr || String(result.error));
  const sockets = [];
  for (const line of result.stdout.split("\n")) {
    if (line.startsWith("f")) sockets.push({});
    if (line.startsWith("d")) sockets.at(-1).id = line.slice(1);
    if (line.startsWith("n")) sockets.at(-1).name = line.slice(1);
  }
  return sockets;
}

function observationPeers(owner, client) {
  const candidates = new Set(
    unixSockets(owner)
      .filter((file) => file.name === socket)
      .map((file) => `->${file.id}`),
  );
  return unixSockets(client).filter((file) => candidates.has(file.name));
}

async function health(port) {
  try {
    const result = await fetch(`http://127.0.0.1:${port}/health`, {
      signal: AbortSignal.timeout(500),
    });
    return result.ok;
  } catch {
    return false;
  }
}

const reservation = () => tcpServer((connection) => connection.destroy());
const fixture = mkdtempSync(join(realpathSync(process.env.HOME), ".k547-"));
const shared = join(fixture, "shared");
const separate = join(fixture, "frontend");
const socket = join(shared, "runtime/integration-admin/integration.sock");
console.log(`Qualification logs: ${diagnostics}`);
process.on("SIGINT", onInterrupt);
process.on("SIGTERM", onInterrupt);
try {
  const activationSocket = join(
    fixture,
    "Library/Application Support/Kiki/FrontendActivation/v1/activation.sock",
  );
  assert(
    Buffer.byteLength(activationSocket) < 104,
    "Disposable HOME makes the Darwin Frontend activation socket path too long",
  );
  const swift = spawnSync(
    "xcrun",
    [
      "swiftc",
      join(workspace, "scripts/apple-app-terminate.swift"),
      "-o",
      join(diagnostics, "app-terminate"),
    ],
    { stdio: "inherit", timeout: 30_000 },
  );
  assert.equal(swift.status, 0, String(swift.error));
  if (interrupted) throw new Error(interrupted);
  await listen(server, 1420, "localhost");
  const blocked = reservation();
  const repair = reservation();
  const control = reservation();
  const audio = reservation();
  const failedPort = await listen(blocked, 0, "127.0.0.1");
  const repairedPort = await listen(repair, 0, "127.0.0.1");
  const wsPort = await listen(control, 0, "127.0.0.1");
  const audioPort = await listen(audio, 0, "127.0.0.1");
  for (const root of [shared, separate]) {
    mkdirSync(root, { mode: 0o700 });
    mkdirSync(join(root, "config"), { mode: 0o700 });
  }
  // Bootstrap identity on the pristine root. Occupied ports keep this launch
  // from acquiring flight while leaving the owner available to quit normally.
  const seed = launch("kiki-integration", shared, "integration-bootstrap", {
    CORE_HTTP_PORT: String(failedPort),
    CORE_WS_PORT: String(wsPort),
    CORE_AUDIO_WS_PORT: String(audioPort),
  });
  await receipt(integration, "bootstrap", seed);
  await quit(seed);
  assert(!existsSync(socket), "Bootstrap Quit did not retire its socket");

  writeFileSync(
    join(shared, "config/.env"),
    `CORE_BIND_ADDR=127.0.0.1\nCORE_HTTP_PORT=${failedPort}\nCORE_WS_PORT=${wsPort}\nCORE_AUDIO_WS_PORT=${audioPort}\n`,
    { mode: 0o600 },
  );
  await close(control);
  await close(audio);
  const owner = launch("kiki-integration", shared);
  await receipt(integration, "bootstrap", owner);
  await until(
    "runtime startup failure",
    () =>
      readFileSync(owner.log, "utf8").includes(
        "Desktop runtime startup failed: could not bind the HTTP listener",
      ),
    owner,
  );
  assert(
    existsSync(socket),
    "Repair requires the admitted administration endpoint",
  );

  const isolated = launch("kiki-frontend", separate, "frontend-separate");
  await receipt(frontend, "bootstrap", isolated);
  await step(frontend, "isolated", isolated);
  assert(
    !existsSync(join(separate, "runtime/integration-admin/integration.sock")),
  );
  await quit(isolated);

  const client = launch("kiki-frontend", shared);
  await receipt(frontend, "bootstrap", client);
  await step(frontend, "select", client);
  const preferences = JSON.parse(
    readFileSync(join(`${shared}-frontend`, "config/frontend.json"), "utf8"),
  );
  const target = JSON.parse(
    readFileSync(join(shared, "config/integration-target.json"), "utf8"),
  );
  assert.equal(typeof target.target_id, "string");
  assert.equal(
    preferences.selected_target_id,
    target.target_id,
    "Frontend settings did not retain the selected Integration target",
  );
  assert(
    !existsSync(join(shared, "config/frontend.json")),
    "Frontend target choice reached the Integration settings directory",
  );
  await close(repair);
  await step(integration, "repair", owner, repairedPort);
  assert(!(await health(repairedPort)), "Repair alone started flight");
  assert(
    !readFileSync(owner.log, "utf8").includes("Desktop runtime ready"),
    "Runtime published readiness before explicit restart",
  );
  await step(integration, "restart", owner);
  await until("restarted Core health", () => health(repairedPort), owner);

  await step(frontend, "observe", client);
  const peers = observationPeers(owner, client);
  assert.equal(peers.length, 1, "Expected one Frontend observation connection");
  const [retired] = peers;
  assert.match(retired.id, /^0x[\da-f]+$/i);
  await step(frontend, "close", client);
  await until(
    "closed Frontend observation socket pair",
    () =>
      !unixSockets(client).some((file) => file.id === retired.id) &&
      !unixSockets(owner).some((file) => `->${file.id}` === retired.name),
    client,
  );
  console.log(JSON.stringify({ event: "observation-socket-retired" }));
  assert(
    await health(repairedPort),
    "Observation close interrupted Integration flight",
  );
  await step(frontend, "reobserve", client);
  assert.equal(
    observationPeers(owner, client).length,
    1,
    "Missing successor socket",
  );
  await quit(client);
  assert.equal(owner.exit, undefined, "Frontend Quit exited Integration");
  assert(
    await health(repairedPort),
    "Frontend Quit interrupted Integration flight",
  );

  await quit(owner);
  const runtimeLog = readFileSync(owner.log, "utf8");
  assert.equal(runtimeLog.split("Desktop runtime ready").length - 1, 1);
  assert.equal(
    runtimeLog.split("Desktop runtime startup failed:").length - 1,
    1,
  );
  assert(
    !existsSync(socket),
    "Integration Quit left its administration socket",
  );
  for (const port of [repairedPort, wsPort, audioPort]) {
    await closeAfterBind(port);
  }
  console.log(
    JSON.stringify({ event: "pass", scenario: "two-product-lifecycle" }),
  );

  const failedRetirement = launch(
    "kiki-integration",
    shared,
    "integration-failed-retirement",
  );
  await receipt(integration, "bootstrap", failedRetirement);
  await until("owned endpoint", () => existsSync(socket), failedRetirement);
  renameSync(socket, socket + ".saved");
  const replacement = "test-owned replacement";
  writeFileSync(socket, replacement, { mode: 0o600, flag: "wx" });
  requestQuit(failedRetirement);
  await until(
    "failed retirement",
    () =>
      readFileSync(failedRetirement.log, "utf8").includes(
        "Desktop retirement failed",
      ),
    failedRetirement,
  );
  await step(integration, "shutdownFailure", failedRetirement);
  assert.equal(
    failedRetirement.exit,
    undefined,
    "Unconfirmed Quit exited the product",
  );
  assert.equal(
    readFileSync(socket, "utf8"),
    replacement,
    "Quit removed the replacement endpoint",
  );
  failedRetirement.process.kill("SIGKILL");
  await failedRetirement.finished;
  console.log(
    JSON.stringify({ event: "pass", scenario: "failed-endpoint-retirement" }),
  );
} finally {
  for (const child of children.reverse()) {
    if (child.exit === undefined) {
      try {
        await quit(child, true);
      } catch {
        child.process.kill("SIGKILL");
      }
    }
    await child.finished;
  }
  await Promise.all(listeners.filter((item) => item.listening).map(close));
  rmSync(fixture, { recursive: true, force: true });
  process.off("SIGINT", onInterrupt);
  process.off("SIGTERM", onInterrupt);
}

async function closeAfterBind(port) {
  const released = reservation();
  await listen(released, port, "127.0.0.1");
  await close(released);
}

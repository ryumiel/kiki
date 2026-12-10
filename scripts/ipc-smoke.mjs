import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { once } from "node:events";
import fs from "node:fs";
import http from "node:http";
import net from "node:net";
import path from "node:path";
import readline from "node:readline";
import WebSocket from "ws";

// Started inside a Windows Job Object by run-ipc-smoke.ps1. This controller
// also runs on POSIX for focused local protocol verification, not Windows proof.
const [binary, rioScript, logDirectory, seconds = "30", fault = "none"] =
  process.argv.slice(2);
assert(
  binary && rioScript && logDirectory,
  "binary, IPC smoke peer and logs required",
);
assert(Number(seconds) > 0 && Number(seconds) <= 300, "invalid timeout");
const deadline = Date.now() + Number(seconds) * 1000;
const log = (name, text) =>
  fs.appendFileSync(path.join(logDirectory, name), text);
const peers = [];
const token = randomBytes(32).toString("hex");
const environment = { RUST_LOG: "info" };
for (const key of ["SystemRoot", "WINDIR", "PATH", "PATHEXT", "TEMP", "TMP"]) {
  if (process.env[key]) environment[key] = process.env[key];
}
const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
function check(label) {
  for (const peer of peers) {
    if (peer.error) throw new Error(`${peer.name} spawn failed: ${peer.error}`);
    if (peer.child.exitCode !== null || peer.child.signalCode !== null) {
      throw new Error(
        `${peer.name} early exit (${peer.child.exitCode ?? peer.child.signalCode}) during ${label}; see ${peer.name}.stderr.log`,
      );
    }
  }
  if (Date.now() >= deadline) throw new Error(`${label} timeout`);
}
function start(name, command, args, env) {
  const child = spawn(command, args, {
    env: { ...environment, ...env },
    cwd: logDirectory, // no ambient .env or installed configuration
    stdio: ["pipe", "pipe", "pipe"],
    windowsHide: true,
  });
  const peer = { name, child, events: [], error: null };
  peers.push(peer);
  child.on("error", (error) => {
    peer.error = error.message;
  });
  // Establish exit observation before any await, including fast startup failure.
  peer.closed = new Promise((resolve) => child.once("close", resolve));
  child.stdout.on("data", (data) => log(`${name}.stdout.log`, data));
  child.stderr.on("data", (data) => log(`${name}.stderr.log`, data));
  const lines = readline.createInterface({ input: child.stdout });
  lines.on("line", (line) => {
    try {
      const event = JSON.parse(line);
      if (peer.events.length < 1000) peer.events.push(event);
    } catch {
      /* retained non-protocol diagnostics */
    }
  });
  child.stdin.on("error", (error) => {
    peer.error = `stdin: ${error.message}`;
  });
  for (const stream of ["stdout", "stderr"]) {
    fs.writeFileSync(path.join(logDirectory, `${name}.${stream}.log`), "", {
      flag: "wx",
    });
  }
  fs.appendFileSync(
    path.join(logDirectory, "pids.jsonl"),
    `${JSON.stringify({ name, pid: child.pid })}\n`,
  );
  return peer;
}
async function waitEvent(peer, predicate, label) {
  for (;;) {
    check(label);
    const failure = peer.events.find((event) => event.event === "failure");
    if (failure)
      throw new Error(`${peer.name} protocol failure: ${failure.error}`);
    const found = peer.events.find(predicate);
    if (found) return found;
    await delay(25);
  }
}
async function ports() {
  const listeners = [net.createServer(), net.createServer()];
  try {
    for (const server of listeners) {
      server.listen(0, "127.0.0.1");
      await once(server, "listening");
    }
    return listeners.map((server) => server.address().port);
  } finally {
    await Promise.all(
      listeners.map(
        (server) => new Promise((resolve) => server.close(resolve)),
      ),
    );
  }
}
function status(port, bearer) {
  return new Promise((resolve, reject) => {
    const request = http.get(
      {
        hostname: "127.0.0.1",
        port,
        path: "/v1/state",
        headers: bearer ? { Authorization: `Bearer ${bearer}` } : {},
      },
      (response) => {
        response.resume();
        resolve(response.statusCode);
      },
    );
    request.setTimeout(Math.max(1, Math.min(500, deadline - Date.now())), () =>
      request.destroy(new Error("HTTP request timeout")),
    );
    request.on("error", reject);
  });
}
async function main() {
  const [controlPort, statePort] = await ports();
  const urls = {
    CORE_WS_URL: `ws://127.0.0.1:${controlPort}`,
    CORE_HTTP_URL: `http://127.0.0.1:${statePort}`,
  };
  fs.writeFileSync(
    path.join(logDirectory, "endpoints.json"),
    JSON.stringify(urls),
  );
  start(
    "core",
    binary,
    fault === "early-exit"
      ? ["--invalid-smoke-option"]
      : ["--simulate", "ready"],
    {
      KIKI_IPC_TOKEN: token,
      CORE_BIND_ADDR: "127.0.0.1",
      CORE_WS_PORT: String(controlPort),
      CORE_HTTP_PORT: String(statePort),
      CORE_ENABLE_CAPABILITY_STREAM: "false",
    },
  );
  // Only connection-refused/short HTTP timeouts are retried during bounded
  // listener startup. A responding endpoint with invalid auth status fails.
  for (;;) {
    check("Core authenticated HTTP readiness");
    try {
      assert.equal(
        await status(statePort),
        401,
        "state must reject unauthenticated access",
      );
      assert.equal(
        await status(statePort, token),
        200,
        "state must accept this attempt's token",
      );
      break;
    } catch (error) {
      if (
        error.code !== "ECONNREFUSED" &&
        error.message !== "HTTP request timeout"
      )
        throw error;
      await delay(25);
    }
  }
  if (fault === "timeout") {
    for (;;) {
      check("injected readiness");
      await delay(25);
    }
  }
  const rio = start("rio", process.execPath, [rioScript], {
    ...urls,
    KIKI_IPC_TOKEN:
      fault === "bad-token" ? randomBytes(32).toString("hex") : token,
  });
  const ready = await waitEvent(
    rio,
    (event) => event.event === "ready",
    "Rio authenticated handshake/state synchronization",
  );
  assert(
    Number.isInteger(ready.revision),
    "ready must report synchronized state revision",
  );
  const competing = new WebSocket(urls.CORE_WS_URL);
  try {
    await new Promise((resolve, reject) => {
      const timer = setTimeout(
        () => reject(new Error("Competing peer was not rejected")),
        Math.max(1, Math.min(5000, deadline - Date.now())),
      );
      competing.on("error", () => {});
      competing.once("close", () => {
        clearTimeout(timer);
        resolve();
      });
    });
  } finally {
    competing.terminate();
  }
  check("single peer admission");
  const callId = randomBytes(16).toString("hex");
  rio.child.stdin.write(
    `${JSON.stringify({
      op: "tool",
      callId,
      intent: "COMMS.TANKER_REQUEST_REFUEL",
      payload: { recipient: "Texaco", input: "radio" },
    })}\n`,
  );
  const result = await waitEvent(
    rio,
    (event) => event.event === "result" && event.callId === callId,
    "correlated tool response",
  );
  assert.equal(result.result?.executed, true, "tool must execute successfully");
  assert.equal(result.result?.outcome, "executed");
  log("result.json", `${JSON.stringify({ passed: true, ready, result })}\n`);
}
let failed = false;
try {
  await main();
} catch (error) {
  failed = true;
  log("failure.log", `${error.stack ?? error}\n`);
} finally {
  // Direct peers do not spawn descendants. Windows wrapper additionally
  // terminates the entire job and confirms zero active processes.
  for (const peer of peers) {
    if (peer.child.exitCode === null && peer.child.signalCode === null)
      peer.child.kill();
  }
  let timer;
  const closed = await Promise.race([
    Promise.all(peers.map((peer) => peer.closed)).then(() => true),
    new Promise((resolve) => {
      timer = setTimeout(() => resolve(false), 3000);
    }),
  ]);
  clearTimeout(timer);
  if (!closed) {
    failed = true;
    log(
      "failure.log",
      "Direct peers did not stop within 3s; Windows job cleanup is still required.\n",
    );
  }
}
process.exit(failed ? 1 : 0);

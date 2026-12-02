/** Bounded, offline two-process qualification. No provider credentials or devices. */
import assert from "node:assert/strict";
import { type ChildProcessWithoutNullStreams, spawn } from "node:child_process";
import { once } from "node:events";
import http from "node:http";
import net from "node:net";
import path from "node:path";
import WebSocket, { WebSocketServer } from "ws";
import { CONTRACT_VERSION } from "../../src/contracts/index";

const root = path.resolve(__dirname, "../../..");
const {
  verifyPortableProducts,
} = require("../../../scripts/prepare-portable-products.cjs");
const headless = verifyPortableProducts({ root }).find(
  (product: { name: string }) => product.name === "kiki-headless",
).executable;
const token = "kiki-local-simulation-fixture-token";
const delay = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
async function bounded<T>(
  promise: Promise<T>,
  label: string,
  ms = 7000,
): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([
      promise,
      new Promise<never>((_, reject) => {
        timer = setTimeout(() => reject(new Error(`${label} timed out`)), ms);
      }),
    ]);
  } finally {
    if (timer) clearTimeout(timer);
  }
}
async function port() {
  const server = net.createServer();
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const value = (server.address() as net.AddressInfo).port;
  await new Promise<void>((resolve) => server.close(() => resolve()));
  return value;
}
type ToolOutcome = { success: boolean; outcome: string; reason?: string };
type ScriptEvent = {
  event: string;
  op?: string;
  callId?: string;
  synchronized?: boolean;
  dispatch?: {
    sent: boolean;
    outcome: string;
    reason: string;
    bindingRetired: boolean;
  } | null;
  result: ToolOutcome | null;
};
const resultOf = (event: ScriptEvent): ToolOutcome => {
  assert(event.result);
  return event.result;
};
class ProcessPeer {
  readonly child: ChildProcessWithoutNullStreams;
  readonly events: ScriptEvent[] = [];
  log = "";
  constructor(
    command: string,
    args: string[],
    env: NodeJS.ProcessEnv,
    cwd = root,
  ) {
    // Deliberately exclude inherited cloud keys and app-data configuration.
    this.child = spawn(command, args, {
      cwd,
      env: { PATH: process.env.PATH, RUST_LOG: "info", ...env },
      stdio: "pipe",
    });
    let buffer = "";
    this.child.stderr.on("data", (bytes) => {
      this.log = (this.log + bytes).slice(-128_000);
    });
    this.child.stdout.on("data", (bytes) => {
      this.log = (this.log + bytes).slice(-128_000);
      buffer += String(bytes);
      let newline = buffer.indexOf("\n");
      while (newline >= 0) {
        const line = buffer.slice(0, newline);
        buffer = buffer.slice(newline + 1);
        try {
          this.events.push(JSON.parse(line));
        } catch {
          /* Rust log line */
        }
        newline = buffer.indexOf("\n");
      }
    });
  }
  async wait(
    event: string,
    predicate: (value: ScriptEvent) => boolean = () => true,
  ) {
    return bounded(
      (async () => {
        const deadline = Date.now() + 6500;
        while (Date.now() < deadline) {
          const i = this.events.findIndex(
            (value) => value.event === event && predicate(value),
          );
          if (i >= 0) return this.events.splice(i, 1)[0];
          const failure = this.events.find(
            (value) => value.event === "failure",
          );
          if (failure || this.child.exitCode !== null)
            throw new Error(`${JSON.stringify(failure)}\n${this.log}`);
          await delay(10);
        }
        throw new Error(`Timed out waiting for ${event}: ${this.log}`);
      })(),
      `${event}: ${this.log}`,
    );
  }
  send(value: unknown) {
    this.child.stdin.write(`${JSON.stringify(value)}\n`);
  }
  async stop() {
    if (this.child.exitCode !== null || this.child.signalCode !== null) return;
    const exit = once(this.child, "exit");
    this.child.kill("SIGINT");
    try {
      await bounded(exit, "child shutdown", 3000);
    } catch {
      this.child.kill("SIGKILL");
      await bounded(exit, "forced shutdown", 1000);
      throw new Error("Child required forced cleanup");
    }
  }
}
async function httpStatus(url: string, auth?: string): Promise<number> {
  return bounded(
    new Promise((resolve, reject) => {
      const req = http.get(
        url,
        { headers: auth ? { Authorization: `Bearer ${auth}` } : {} },
        (res) => {
          res.resume();
          resolve(res.statusCode ?? 0);
        },
      );
      req.setTimeout(1000, () => req.destroy(new Error("HTTP probe timeout")));
      req.on("error", reject);
    }),
    "HTTP status",
  );
}
async function waitCore(url: string) {
  await bounded(
    (async () => {
      const deadline = Date.now() + 6000;
      while (Date.now() < deadline) {
        try {
          if ((await httpStatus(`${url}/health`)) === 200) return;
        } catch {}
        await delay(25);
      }
      throw new Error("Core startup timed out");
    })(),
    "Core startup",
  );
}
async function rawSession(
  url: string,
  auth: string,
  version = CONTRACT_VERSION,
) {
  const socket = new WebSocket(url);
  const messages: Array<{
    type: string;
    reason?: string;
    payload: { executed: boolean };
    entries?: Array<{ id: string }>;
  }> = [];
  socket.on("message", (bytes) => messages.push(JSON.parse(String(bytes))));
  socket.on("error", () => {});
  await bounded(once(socket, "open"), "raw socket open");
  socket.send(
    JSON.stringify({
      type: "handshake",
      role: "rio",
      version,
      auth_token: auth,
      capability_stream_v1: true,
    }),
  );
  return { socket, messages };
}
async function closeSocket(socket: WebSocket) {
  if (socket.readyState === WebSocket.CLOSED) return;
  const closed = once(socket, "close");
  socket.close();
  await bounded(closed, "socket close");
  await delay(30);
}
const proposal = (callId: string) => ({
  callId,
  name: "execute_comm",
  arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL", recipient: "Texaco" },
});

async function scenario(name: string, expected?: string) {
  const controlPort = await port();
  const statePort = await port();
  const coreUrl = `ws://127.0.0.1:${controlPort}`;
  const stateUrl = `http://127.0.0.1:${statePort}`;
  const core = new ProcessPeer(headless, ["--simulate", name], {
    KIKI_IPC_TOKEN: token,
    CORE_WS_PORT: String(controlPort),
    CORE_HTTP_PORT: String(statePort),
    CORE_ENABLE_CAPABILITY_STREAM: "true",
  });
  let rio: ProcessPeer | null = null;
  let proxy: WebSocketServer | null = null;
  const peers = new Set<WebSocket>();
  const timers = new Set<ReturnType<typeof setTimeout>>();
  const failures: unknown[] = [];
  try {
    await waitCore(stateUrl);
    assert.equal(await httpStatus(`${stateUrl}/v1/state`), 401);
    assert.equal(await httpStatus(`${stateUrl}/v1/state`, token), 200);
    if (name === "ready") {
      for (const [auth, version, reason] of [
        ["wrong", CONTRACT_VERSION, "auth_failed"],
        [token, "99.0.0", "version_mismatch"],
      ]) {
        const raw = await rawSession(coreUrl, auth, version);
        await bounded(once(raw.socket, "close"), "rejected auth/version");
        assert(
          raw.messages.some(
            (value) => value.type === "shutdown" && value.reason === reason,
          ),
        );
        await delay(30);
      }
      const raw = await rawSession(coreUrl, token);
      await bounded(
        (async () => {
          const deadline = Date.now() + 5000;
          while (
            !raw.messages.some(
              (value) => value.type === "capability_snapshot",
            ) &&
            Date.now() < deadline
          )
            await delay(10);
        })(),
        "capability snapshot",
      );
      assert(
        raw.messages.some((value) =>
          value.entries?.some(
            (entry) => entry.id === "COMMS.TANKER_REQUEST_REFUEL",
          ),
        ),
      );
      const competing = new WebSocket(coreUrl);
      competing.on("error", () => {});
      await bounded(
        new Promise<void>((resolve) => competing.on("close", () => resolve())),
        "single Rio owner rejection",
      );
      const request = {
        type: "tool_request",
        payload: {
          version: CONTRACT_VERSION,
          intent: "COMMS.TANKER_REQUEST_REFUEL",
          context_id: "rio-conversation",
          payload: { recipient: "Texaco", input: "radio" },
          trace_id: "duplicate-wire-trace",
        },
      };
      raw.socket.send(JSON.stringify(request));
      raw.socket.send(JSON.stringify(request));
      await bounded(
        (async () => {
          const deadline = Date.now() + 5000;
          while (
            raw.messages.filter((value) => value.type === "tool_response")
              .length < 2 &&
            Date.now() < deadline
          )
            await delay(10);
        })(),
        "duplicate result",
      );
      const responses = raw.messages.filter(
        (value) => value.type === "tool_response",
      );
      assert.deepEqual(responses[0], responses[1]);
      assert.equal(responses[0].payload.executed, true);
      await closeSocket(raw.socket);
    }
    let mode = "normal";
    let dispatches = 0;
    proxy = new WebSocketServer({
      host: "127.0.0.1",
      port: 0,
      maxPayload: 256 * 1024,
    });
    await once(proxy, "listening");
    proxy.on("connection", (downstream) => {
      const upstream = new WebSocket(coreUrl);
      peers.add(downstream);
      peers.add(upstream);
      const queued: Array<{ bytes: WebSocket.RawData; binary: boolean }> = [];
      upstream.on("open", () => {
        for (const value of queued)
          upstream.send(value.bytes, { binary: value.binary });
        queued.length = 0;
      });
      downstream.on("message", (bytes, binary) => {
        const frame = binary ? null : JSON.parse(String(bytes));
        if (frame?.type === "tool_request") dispatches++;
        if (upstream.readyState === WebSocket.OPEN)
          upstream.send(bytes, { binary });
        else if (queued.length < 16) queued.push({ bytes, binary });
        else downstream.terminate();
      });
      upstream.on("message", (bytes, binary) => {
        const frame = binary ? null : JSON.parse(String(bytes));
        if (frame?.type === "tool_response" && mode === "disconnect") {
          downstream.terminate();
          upstream.terminate();
          return;
        }
        if (frame?.type === "tool_response" && mode === "delay") {
          const timer = setTimeout(() => {
            timers.delete(timer);
            if (downstream.readyState === WebSocket.OPEN)
              downstream.send(bytes, { binary });
          }, 800);
          timers.add(timer);
          return;
        }
        if (downstream.readyState === WebSocket.OPEN)
          downstream.send(bytes, { binary });
      });
      for (const socket of [downstream, upstream]) {
        socket.on("error", () => {});
        socket.on("close", () => {
          peers.delete(socket);
          const other = socket === downstream ? upstream : downstream;
          if (other.readyState !== WebSocket.CLOSED) other.terminate();
        });
      }
    });
    const proxyPort = (proxy.address() as net.AddressInfo).port;
    rio = new ProcessPeer(
      process.execPath,
      ["--require", "tsx/cjs", "-e", "require('./src/cli-simulation.ts')"],
      {
        KIKI_IPC_TOKEN: token,
        CORE_WS_URL: `ws://127.0.0.1:${proxyPort}`,
        CORE_HTTP_URL: stateUrl,
      },
      path.join(root, "rio"),
    );
    await rio.wait("ready");
    rio.send({ op: "tool", proposal: proposal("first") });
    const first = resultOf(await rio.wait("result"));
    assert.equal(first.success, name === "ready");
    if (expected) assert.equal(first.reason, expected);
    await rio.wait("ack");
    rio.send({ op: "tool", proposal: proposal("first") });
    assert.equal((await rio.wait("result")).result, null);
    await rio.wait("ack");
    assert.equal(dispatches, 1);
    if (name === "ready") {
      mode = "delay";
      rio.send({ op: "tool", proposal: proposal("delayed") });
      const delayed = await rio.wait(
        "result",
        (event) => event.callId === "delayed",
      );
      assert.equal(resultOf(delayed).outcome, "unknown");
      assert.deepEqual(delayed.dispatch, {
        sent: true,
        outcome: "unknown",
        reason: "TIMEOUT",
        bindingRetired: false,
      });
      assert.equal((await rio.wait("ack")).synchronized, true);
      await delay(900);
      assert(!rio.events.some((event) => event.event === "result"));
      mode = "disconnect";
      const beforeDisconnect = dispatches;
      rio.send({ op: "tool", proposal: proposal("lost") });
      const lost = await rio.wait("result", (event) => event.callId === "lost");
      assert.deepEqual(lost.dispatch, {
        sent: true,
        outcome: "unknown",
        reason: "CORE_UNAVAILABLE",
        bindingRetired: true,
      });
      assert.equal(lost.result, null);
      assert.equal((await rio.wait("ack")).synchronized, false);
      assert.equal(dispatches, beforeDisconnect + 1);
      mode = "normal";
      await delay(100);
      rio.send({ op: "reconnect" });
      assert.equal(
        (await rio.wait("ack", (e) => e.op === "reconnect")).synchronized,
        true,
      );
      rio.send({ op: "tool", proposal: proposal("lost") });
      assert.equal((await rio.wait("result")).result, null);
      await rio.wait("ack");
      assert.equal(dispatches, 3);
      rio.send({ op: "replace" });
      await rio.wait("ack");
      rio.send({ op: "tool", proposal: proposal("fresh-session") });
      assert.equal(resultOf(await rio.wait("result")).success, true);
      await rio.wait("ack");
      assert.equal(dispatches, 4);
      // One raw duplicate execution + four distinct Rio dispatches, including
      // unknown results. A late result or reconnect never caused replay.
      assert.equal((core.log.match(/SIMULATION executed #/g) ?? []).length, 5);
    }
    rio.send({ op: "shutdown" });
    await bounded(once(rio.child, "exit"), "Rio clean exit");
    assert.equal(rio.child.exitCode, 0);
    console.log(
      `PASS ${name}: authenticated separate processes, Core validation, duplicate suppression${name === "ready" ? ", timeout, late result, uncertain disconnect, resync, replacement" : ""}`,
    );
  } catch (error) {
    failures.push(error);
  } finally {
    for (const timer of timers) clearTimeout(timer);
    try {
      await rio?.stop();
    } catch (error) {
      failures.push(error);
    }
    for (const socket of peers) socket.terminate();
    try {
      if (proxy)
        await bounded(
          new Promise<void>((resolve) => proxy?.close(() => resolve())),
          "proxy cleanup",
          2000,
        );
    } catch (error) {
      failures.push(error);
    }
    try {
      await core.stop();
    } catch (error) {
      failures.push(error);
    }
  }
  if (failures.length === 1) throw failures[0];
  if (failures.length > 1)
    throw new AggregateError(failures, `${name}: scenario and cleanup failed`);
}
async function main() {
  await scenario("ready");
  await scenario("unavailable", "RECIPIENT_NOT_AVAILABLE");
  await scenario("stale", "RECIPIENT_NOT_AVAILABLE");
  await scenario("rejected", "RADIO_NOT_TUNED");
  await scenario("execution-timeout", "NOT_IMPLEMENTED");
  await assert.rejects(scenario("invalid-scenario"), /Core startup timed out/);
  console.log(
    "PASS startup failure: bounded probe loop and child/port cleanup",
  );
}
void main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});

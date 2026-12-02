/** General runs Core-free; the separate DCS regression uses simulated Core. */
import assert from "node:assert/strict";
import {
  type ChildProcessWithoutNullStreams,
  spawn,
  spawnSync,
} from "node:child_process";
import { once } from "node:events";
import { existsSync, mkdtempSync, rmSync, statSync } from "node:fs";
import http from "node:http";
import net from "node:net";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import WebSocket, { WebSocketServer } from "ws";
import type { ClientSnapshot } from "../../../desktop/src/contracts/ClientSnapshot";
import buildEvidence from "../../../scripts/apple-build-evidence.cjs";
import { CONTRACT_VERSION } from "../../src/contracts/index";
import { DeterministicProvider } from "../../src/conversation/deterministic";
import type { NativeTurnIdentity } from "../../src/conversation/provider";
import { ConversationSession } from "../../src/conversation/session";
import { LESSON } from "../../src/conversation/training-drill";
import { createDeterministicTrainingFixture } from "../../src/conversation/training-fixture";
import type { SceneDirection } from "../../src/conversation/training-scene";
import { RioCoordinator } from "../../src/coordinator/coordinator";
import {
  buildStateContextPrompt,
  CoreStateClient,
} from "../../src/core/state-client";
import { NativeGateway } from "../../src/transport/native-gateway";
import type { ClientEndpoint } from "../../src/transport/remote-endpoint";

const root = path.resolve(__dirname, "../../..");
const tcp = process.argv.includes("--tcp");
const binding = (port = 0): ClientEndpoint =>
  tcp
    ? { transport: "tcp", host: "127.0.0.1", port, allowLan: false }
    : { transport: "unix" };
function workerEnvironment(gateway: NativeGateway, privateRoot: string) {
  const address = gateway.address;
  if (tcp) assert(address, "TCP qualification must use a real TCP listener");
  return {
    KIKI_NATIVE_ENDPOINT: path.join(
      privateRoot,
      "runtime/rio-client/control.sock",
    ),
    KIKI_DATA_DIR: privateRoot,
    ...(address
      ? { KIKI_RIO_CLIENT_ENDPOINT: `tcp://127.0.0.1:${address.port}` }
      : {}),
  };
}
const token = "kiki-native-offline-fixture-token";
const cancellation = new AbortController();
const sleep = (ms: number) =>
  delay(ms, undefined, { signal: cancellation.signal });
const within = async <T>(
  work: Promise<T>,
  label: string,
  ms = 7000,
  cancellable = true,
): Promise<T> => {
  let timer: NodeJS.Timeout | undefined;
  let abort: (() => void) | undefined;
  try {
    return await Promise.race([
      work,
      ...(cancellable
        ? [
            new Promise<never>((_, reject) => {
              abort = () => reject(cancellation.signal.reason);
              if (cancellation.signal.aborted) abort();
              else
                cancellation.signal.addEventListener("abort", abort, {
                  once: true,
                });
            }),
          ]
        : []),
      new Promise<never>((_, reject) => {
        timer = setTimeout(() => reject(new Error(`${label} timed out`)), ms);
      }),
    ]);
  } finally {
    if (timer) clearTimeout(timer);
    if (abort) cancellation.signal.removeEventListener("abort", abort);
  }
};
function childExit(child: ChildProcessWithoutNullStreams): Promise<void> {
  if (child.exitCode !== null || child.signalCode !== null)
    return Promise.resolve();
  return new Promise<void>((resolve, reject) => {
    child.once("exit", () => resolve());
    child.once("error", reject);
  });
}
async function until(
  predicate: () => boolean | Promise<boolean>,
  label: string,
  ms = 7000,
) {
  const deadline = Date.now() + ms;
  while (Date.now() < deadline) {
    cancellation.signal.throwIfAborted();
    if (await predicate()) return;
    await sleep(10);
  }
  throw new Error(`${label} timed out`);
}
async function port(): Promise<number> {
  const server = net.createServer();
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const number = (server.address() as net.AddressInfo).port;
  await new Promise<void>((resolve) => server.close(() => resolve()));
  return number;
}
async function health(url: string): Promise<boolean> {
  return new Promise((resolve) => {
    const req = http.get(`${url}/health`, (res) => {
      res.resume();
      resolve(res.statusCode === 200);
    });
    req.setTimeout(500, () => req.destroy());
    req.on("error", () => resolve(false));
  });
}
async function assertSocketRefused(url: string): Promise<void> {
  const socket = new WebSocket(url);
  try {
    const result = await within(
      new Promise<"open" | "refused">((resolve) => {
        socket.once("open", () => resolve("open"));
        socket.once("error", () => resolve("refused"));
      }),
      "Kiki Frontend voice has no Integration PCM listener",
      1000,
    );
    assert.equal(
      result,
      "refused",
      "Kiki Frontend voice allocated Integration PCM ingress",
    );
  } finally {
    socket.terminate();
  }
}
type PeerEvent = {
  event: string;
  accepted?: boolean;
  snapshot: ClientSnapshot;
  media?: {
    capturing: boolean;
    output_active: boolean;
    played_samples: number;
    output_samples?: number;
    output_done?: boolean;
    live?: { output_id: number | null; played: number; completed: boolean };
  };
};
type TrainingPlaybackProof = {
  turn: NativeTurnIdentity;
  generation: number;
  operation: () => string | null;
  output: () => {
    turn: NativeTurnIdentity;
    outputId: number;
    finalSamples: number;
  } | null;
  acknowledged: () => NativeTurnIdentity | null;
  ended: () => string | null;
};
// Private offline-harness seam; importing this file launches no peers.
export async function waitForTrainingPlayback(
  client: Pick<Peer, "send" | "event">,
  proof: TrainingPlaybackProof,
) {
  const deadline = Date.now() + 7000;
  const sameTurn = (turn: NativeTurnIdentity | null) =>
    turn?.operationId === proof.turn.operationId &&
    turn.utteranceId === proof.turn.utteranceId &&
    turn.authorityEpoch === proof.turn.authorityEpoch;
  let last: PeerEvent | undefined;
  let drained = false;
  let outputId: number | null = null;
  const active = () => {
    assert.equal(
      proof.operation(),
      proof.turn.operationId,
      "Training operation lost",
    );
    if (last) {
      assert.equal(
        last.snapshot.operation_active,
        true,
        "Training worker operation lost",
      );
      assert.equal(
        last.snapshot.operation_generation,
        proof.generation,
        "Training operation replaced",
      );
    }
  };
  const event = async (name: string) => {
    last = await client.event(
      name,
      () => true,
      Math.max(1, deadline - Date.now()),
    );
    assert(Date.now() < deadline, "Training playback deadline elapsed");
    active();
    return last;
  };
  try {
    await until(async () => {
      active();
      client.send({ op: "media" });
      const { media } = await event("media");
      const output = proof.output();
      if (!output || !sameTurn(output.turn)) return false;
      assert.equal(
        output.finalSamples,
        960,
        "Training fixture wire frame count",
      );
      if (!drained) {
        if (
          media?.output_active !== true ||
          media.output_samples !== 960 ||
          media.output_done !== true ||
          media.live?.output_id !== output.outputId
        )
          return false;
        outputId = output.outputId;
        client.send({ op: "drain", frames: 1920 });
        drained = true;
        await event("drain");
        return false;
      }
      return (
        output.outputId === outputId &&
        media?.output_active === false &&
        media.live?.output_id === outputId &&
        media.live.completed === true &&
        media.live.played === 960 &&
        sameTurn(proof.acknowledged())
      );
    }, "measured Training playback");
  } catch (cause) {
    // Whitelist private proof facts, not transcript/provider context or env.
    const bounded = (value: unknown) => String(value ?? "none").slice(0, 512);
    const facts = JSON.stringify({
      turn: proof.turn,
      operation: proof.operation(),
      ended: bounded(proof.ended()),
      drained,
      outputId,
      worker: last && {
        active: last.snapshot.operation_active,
        generation: last.snapshot.operation_generation,
        recovery: bounded(last.snapshot.recovery),
        media: last.media && {
          active: last.media.output_active,
          samples: last.media.output_samples,
          done: last.media.output_done,
          outputId: last.media.live?.output_id,
          played: last.media.live?.played,
          completed: last.media.live?.completed,
        },
      },
      acknowledged: proof.acknowledged(),
    });
    throw new Error(
      `Training playback failure: ${credentialDiagnostic(facts) ? "[credential-bearing diagnostics omitted]" : facts.slice(-4096)}`,
      { cause },
    );
  }
}
// Follow the offline trace convention: omit credential-bearing text rather
// than guessing which fragment is safe. Never inspect or print ambient env.
function credentialDiagnostic(text: string): boolean {
  return (
    text.includes(token) ||
    /Bearer\s|openai-insecure-api-key\.|sk-|(?:authorization|access_token|refresh_token|client_secret|api_key|KIKI_IPC_TOKEN|token)["']?\s*[:=]/i.test(
      text,
    )
  );
}
export class Peer {
  readonly child: ChildProcessWithoutNullStreams;
  readonly events: PeerEvent[] = [];
  private partial = "";
  diagnostic = "";
  private spawnError: Error | null = null;
  private credentialOutput = false;
  private readonly expectedEndpoint: string | undefined;
  constructor(
    command: string,
    args: string[],
    env: NodeJS.ProcessEnv,
    cwd = root,
  ) {
    this.expectedEndpoint =
      env.KIKI_RIO_CLIENT_ENDPOINT ?? env.KIKI_NATIVE_ENDPOINT;
    this.child = spawn(command, args, {
      cwd,
      env: { PATH: process.env.PATH, RUST_LOG: "info", ...env },
      stdio: "pipe",
    });
    this.child.on("error", (error) => {
      this.spawnError = error;
    });
    this.child.stdout.on("data", (data) => {
      this.partial += String(data);
      this.credentialOutput ||= credentialDiagnostic(this.partial);
      let index = this.partial.indexOf("\n");
      while (index >= 0) {
        const line = this.partial.slice(0, index);
        this.partial = this.partial.slice(index + 1);
        index = this.partial.indexOf("\n");
        if (line.length > 16_384 || this.events.length >= 512) {
          this.diagnostic = "child output capacity exceeded";
          this.child.kill("SIGKILL");
          return;
        }
        try {
          const value = JSON.parse(line);
          if (typeof value?.event === "string")
            this.events.push(value as PeerEvent);
          else this.diagnostic = `${this.diagnostic}${line}\n`.slice(-4096);
        } catch {
          this.diagnostic = `${this.diagnostic}${line}\n`.slice(-4096);
        }
      }
      if (this.partial.length > 16_384) {
        this.diagnostic = "child stdout line exceeded 16 KiB";
        this.child.kill("SIGKILL");
      }
    });
    this.child.stderr.on("data", (data) => {
      // Check before truncation, including markers split across chunks. Once
      // sensitive output is seen, a later tail cannot reveal its suffix.
      this.credentialOutput ||= credentialDiagnostic(
        `${this.diagnostic}${data}`,
      );
      this.diagnostic = `${this.diagnostic}${data}`.slice(-4096);
    });
  }
  endpointFailure(endpoint: string, cause: unknown): Error {
    const spawnError = this.spawnError ? String(this.spawnError) : "none";
    const sensitive = this.credentialOutput || credentialDiagnostic(spawnError);
    const diagnostic = sensitive
      ? "[credential-bearing child diagnostics omitted]"
      : `${this.diagnostic}${this.partial}`.slice(-4096);
    return new Error(
      `production native endpoint failure: endpoint=${endpoint} endpoint_bytes=${Buffer.byteLength(endpoint, "utf8")} pid=${this.child.pid ?? "unassigned"} exit=${this.child.exitCode} signal=${this.child.signalCode} spawn_error=${sensitive ? "[omitted]" : spawnError.slice(-512)} diagnostics=${diagnostic}`,
      { cause },
    );
  }
  send(command: unknown) {
    this.child.stdin.write(`${JSON.stringify(command)}\n`);
  }
  async event(
    name: string,
    predicate: (event: PeerEvent) => boolean = () => true,
    ms = 7000,
  ): Promise<PeerEvent> {
    const deadline = Date.now() + ms;
    while (Date.now() < deadline) {
      const found = this.events.findIndex(
        (event) => event.event === name && predicate(event),
      );
      if (found >= 0) {
        const event = this.events.splice(found, 1)[0];
        if (name === "ready" && this.expectedEndpoint)
          assert.equal(event.snapshot.endpoint, this.expectedEndpoint);
        return event;
      }
      if (
        this.spawnError ||
        this.child.exitCode !== null ||
        this.child.signalCode !== null
      )
        throw new Error(
          `${name}: child stopped: ${this.spawnError ?? this.child.exitCode ?? this.child.signalCode}: ${this.diagnostic}`,
        );
      await sleep(10);
    }
    throw new Error(`${name} timed out: ${this.diagnostic}`);
  }
  async stop() {
    if (this.child.exitCode !== null || this.child.signalCode !== null) return;
    const exit = childExit(this.child);
    this.child.kill("SIGINT");
    try {
      await within(exit, "child stop", 2000, false);
    } catch {
      this.child.kill("SIGKILL");
      await within(exit, "child kill", 1000, false);
    }
  }
}

export function builtBinary(args: string[], expected: string): string {
  const command = ["cargo", ...args, "--locked", "--message-format=json"];
  const captureDirectory = process.env.KIKI_APPLE_BUILD_CAPTURE_DIR;
  const invocation = {
    checkout: process.env.KIKI_APPLE_BUILD_CAPTURE_CHECKOUT ?? "",
    host: process.env.KIKI_APPLE_BUILD_CAPTURE_HOST ?? "",
    cwd: root,
    command,
  };
  if (captureDirectory)
    buildEvidence.validateBuildCapture(captureDirectory, expected, invocation);
  const result = spawnSync(command[0], command.slice(1), {
    cwd: root,
    env: {
      PATH: process.env.PATH,
      HOME: process.env.HOME,
      CARGO_HOME: process.env.CARGO_HOME,
      RUSTUP_HOME: process.env.RUSTUP_HOME,
      CARGO_TARGET_DIR: process.env.CARGO_TARGET_DIR,
      VOSK_LIB_DIR: process.env.VOSK_LIB_DIR,
      TMPDIR: process.env.TMPDIR,
      SDKROOT: process.env.SDKROOT,
      MACOSX_DEPLOYMENT_TARGET: process.env.MACOSX_DEPLOYMENT_TARGET,
      DEVELOPER_DIR: process.env.DEVELOPER_DIR,
      CARGO_NET_OFFLINE: process.env.CARGO_NET_OFFLINE,
      CARGO_INCREMENTAL: process.env.CARGO_INCREMENTAL,
      RUSTC_WRAPPER: process.env.RUSTC_WRAPPER,
      RUSTC_WORKSPACE_WRAPPER: process.env.RUSTC_WORKSPACE_WRAPPER,
      CARGO_BUILD_JOBS: "2",
    },
    encoding: "utf8",
    timeout: 600_000,
    maxBuffer: 64 * 1024 * 1024,
  });
  if (captureDirectory) {
    // The owning parent exclusively allocated this per-transport directory.
    // Preserve even failed build output; only successful compilation gets a receipt.
    buildEvidence.retainBuildOutput(
      captureDirectory,
      expected,
      result.stdout ?? "",
      result.stderr ?? "",
    );
  }
  if (result.error || result.status !== 0 || result.signal !== null)
    throw new Error(
      `${expected} build failed: ${String(result.error ?? result.stderr).slice(-4096)}`,
    );
  const artifacts = result.stdout.split("\n").flatMap((line) => {
    try {
      const value = JSON.parse(line);
      return value.reason === "compiler-artifact" &&
        value.executable &&
        value.target?.name === expected
        ? [value.executable as string]
        : [];
    } catch {
      return [];
    }
  });
  assert.equal(
    artifacts.length,
    1,
    `${expected} build emitted ambiguous executable artifacts`,
  );
  const binary = artifacts[0];
  if (!binary || !path.isAbsolute(binary) || !existsSync(binary))
    throw new Error(`${expected} build emitted no executable artifact`);
  if (captureDirectory)
    buildEvidence.saveBuildCapture(
      captureDirectory,
      expected,
      invocation,
      { code: result.status, signal: result.signal },
      binary,
    );
  return binary;
}

export async function waitForProductionEndpoint(rio: Peer, endpoint: string) {
  try {
    await until(
      () =>
        tcp
          ? rio.diagnostic.includes("Native client listener ready")
          : existsSync(endpoint),
      "production native endpoint",
    );
  } catch (error) {
    // Freeze current child facts before productionSourceRace starts cleanup.
    throw rio.endpointFailure(endpoint, error);
  }
}

export async function productionSourceRace(
  workerBinary: string,
  coreUrl: string,
  stateUrl: string,
) {
  const audioPort = await port();
  const coreAudio = new WebSocketServer({ port: 0, host: "127.0.0.1" });
  await once(coreAudio, "listening");
  let coreAudioConnections = 0;
  coreAudio.on("connection", () => coreAudioConnections++);
  const coreAudioUrl = `ws://127.0.0.1:${(coreAudio.address() as net.AddressInfo).port}`;
  const sourceRoot = mkdtempSync("/private/tmp/kiki-source-");
  const endpoint = path.join(sourceRoot, "runtime/rio-client/control.sock");
  const remotePort = tcp ? await port() : undefined;
  const rioEndpointEnv = tcp
    ? {
        RIO_CLIENT_TRANSPORT: "tcp",
        RIO_REMOTE_LISTEN: `127.0.0.1:${remotePort}`,
      }
    : {};
  const clientEndpointEnv = tcp
    ? { KIKI_RIO_CLIENT_ENDPOINT: `tcp://127.0.0.1:${remotePort}` }
    : {};
  const rio = new Peer(
    process.execPath,
    ["--require", "tsx/cjs", "-e", "require('./src/index.ts')"],
    {
      ...rioEndpointEnv,
      KIKI_DATA_DIR: sourceRoot,
      KIKI_IPC_TOKEN: token,
      RIO_CLOUD_SOURCE: "kiki_frontend",
      RIO_PROVIDER: "deterministic",
      CORE_WS_URL: coreUrl,
      CORE_HTTP_URL: stateUrl,
      AUDIO_WS_PORT: String(audioPort),
      CORE_AUDIO_WS_URL: coreAudioUrl,
    },
    path.join(root, "rio"),
  );
  let client: Peer | undefined;
  let testError: unknown;
  const cleanupFailures: unknown[] = [];
  try {
    await waitForProductionEndpoint(rio, endpoint);
    await assertSocketRefused(`ws://127.0.0.1:${audioPort}/?token=${token}`);
    client = new Peer(
      workerBinary,
      [
        "--ignored",
        "--exact",
        "client_transport::client_transport_offline_peer_driver::offline_native_peer_driver",
        "--nocapture",
      ],
      {
        ...clientEndpointEnv,
        KIKI_NATIVE_ENDPOINT: endpoint,
        KIKI_DATA_DIR: sourceRoot,
      },
    );
    await client.event("ready");
    const nativeClient = client;
    await until(async () => {
      nativeClient.send({ op: "snapshot" });
      return (await nativeClient.event("snapshot")).snapshot.core_ready;
    }, "production Rio Core readiness");
    client.send({ op: "start" });
    assert.equal(
      (await client.event("start")).snapshot.operation_active,
      true,
      "native ingress admits Start without legacy audio resources",
    );
    await assertSocketRefused(`ws://127.0.0.1:${audioPort}/?token=${token}`);
    assert.equal(
      coreAudioConnections,
      0,
      "Kiki Frontend voice connected Core audio",
    );
    client.send({ op: "press" });
    await client.event("press");
    client.send({ op: "samples", count: 480 });
    await client.event("samples");
    client.send({ op: "release" });
    await client.event("release");
    client.send({ op: "end" });
    await client.event("end");
    client.send({ op: "quit" });
    await client.event("quit");
    await within(childExit(client.child), "production client quit", 3000);
    assert.equal(client.child.exitCode, 0);
    assert.equal(
      coreAudioConnections,
      0,
      "native Core audio remained disabled",
    );
    await assertSocketRefused(`ws://127.0.0.1:${audioPort}/?token=${token}`);
    assert.equal(
      rio.child.exitCode,
      null,
      "production Rio process survives client quit",
    );
    assert.equal(
      await health(stateUrl),
      true,
      "Core survives production client quit",
    );
    console.log(
      "PASS production native-source process: client admitted without legacy PCM or Core audio; Rio and Core survive client quit",
    );
  } catch (error) {
    testError = error;
  } finally {
    for (const cleanup of [
      () => client?.stop(),
      async () => {
        for (const socket of coreAudio.clients) socket.terminate();
        await new Promise<void>((resolve) => coreAudio.close(() => resolve()));
      },
      () => rio.stop(),
      () => {
        if (rio.child.exitCode === null && rio.child.signalCode === null)
          throw new Error(
            `retaining source root for live Rio child: ${sourceRoot}`,
          );
        rmSync(sourceRoot, { recursive: true, force: true });
      },
    ])
      try {
        await cleanup();
      } catch (error) {
        cleanupFailures.push(error);
      }
  }
  if (testError && cleanupFailures.length)
    throw new AggregateError(
      [testError, ...cleanupFailures],
      "source race and cleanup failed",
    );
  if (testError) throw testError;
  if (cleanupFailures.length)
    throw new AggregateError(cleanupFailures, "source race cleanup failed");
}

async function generalProductionStartup(
  workerBinary: string,
  mode: "general" | "training" = "general",
) {
  // These TCP counters supply no Core protocol, state or simulator behavior.
  // Any control, HTTP or audio connection is a General composition failure.
  const attempted = { connections: 0 };
  const sentinel = net.createServer((socket) => {
    attempted.connections++;
    socket.destroy();
  });
  await new Promise<void>((resolve) =>
    sentinel.listen(0, "127.0.0.1", resolve),
  );
  const corePort = (sentinel.address() as net.AddressInfo).port;
  const audioPort = await port();
  const sourceRoot = mkdtempSync("/private/tmp/kiki-general-source-");
  const endpoint = path.join(sourceRoot, "runtime/rio-client/control.sock");
  const remotePort = tcp ? await port() : undefined;
  const rioEndpointEnv = tcp
    ? {
        RIO_CLIENT_TRANSPORT: "tcp",
        RIO_REMOTE_LISTEN: `127.0.0.1:${remotePort}`,
      }
    : {};
  const clientEndpointEnv = tcp
    ? { KIKI_RIO_CLIENT_ENDPOINT: `tcp://127.0.0.1:${remotePort}` }
    : {};
  const rio = new Peer(
    process.execPath,
    ["--require", "tsx/cjs", "-e", "require('./src/index.ts')"],
    {
      ...rioEndpointEnv,
      KIKI_DATA_DIR: sourceRoot,
      RIO_CONVERSATION_MODE: mode,
      RIO_CLOUD_SOURCE: "kiki_frontend",
      RIO_PROVIDER: "deterministic",
      CORE_WS_URL: `ws://127.0.0.1:${corePort}`,
      CORE_HTTP_URL: `http://127.0.0.1:${corePort}`,
      CORE_AUDIO_WS_URL: `ws://127.0.0.1:${corePort}`,
      AUDIO_WS_PORT: String(audioPort),
      // No IPC token: General must not authenticate with Core.
    },
    path.join(root, "rio"),
  );
  let client: Peer | undefined;
  let testError: unknown;
  const cleanupFailures: unknown[] = [];
  try {
    if (mode === "training") {
      await within(
        childExit(rio.child),
        "unsupported Training startup exit",
        15000,
      );
      assert.equal(rio.child.exitCode, 1);
      assert.ok(rio.diagnostic.includes("TRAINING_DETERMINISTIC_UNSUPPORTED"));
      assert.equal(attempted.connections, 0);
      assert.equal(
        existsSync(endpoint),
        false,
        "failed startup removes its endpoint",
      );
      await assertSocketRefused(`ws://127.0.0.1:${audioPort}`);
      console.log(
        "PASS deterministic Training startup rejects unavailable fixture controls before accepting a session",
      );
    } else {
      await until(
        () =>
          tcp
            ? rio.diagnostic.includes("Native client listener ready")
            : existsSync(endpoint),
        "production General endpoint",
      );
      await assertSocketRefused(`ws://127.0.0.1:${audioPort}`);
      client = new Peer(
        workerBinary,
        [
          "--ignored",
          "--exact",
          "client_transport::client_transport_offline_peer_driver::offline_native_peer_driver",
          "--nocapture",
        ],
        {
          ...clientEndpointEnv,
          KIKI_DATA_DIR: sourceRoot,
          KIKI_NATIVE_ENDPOINT: endpoint,
        },
      );
      const ready = (await client.event("ready")).snapshot;
      assert.equal(ready.conversation_mode, mode);
      assert.equal(ready.core_applicable, false);
      assert.equal(ready.core_ready, false);
      client.send({ op: "start" });
      const started = (await client.event("start")).snapshot;
      assert.equal(started.operation_active, true);
      assert.equal(started.provider_ready, true);
      client.send({ op: "press" });
      await client.event("press");
      client.send({ op: "samples", count: 967 });
      await client.event("samples");
      client.send({ op: "release" });
      await client.event("release");
      client.send({ op: "end" });
      assert.equal(
        (await client.event("end")).snapshot.operation_active,
        false,
      );
      client.send({ op: "start" });
      assert.equal(
        (await client.event("start")).snapshot.operation_active,
        true,
      );
      client.send({ op: "end" });
      await client.event("end");
      client.send({ op: "quit" });
      await client.event("quit");
      await within(childExit(client.child), "General client quit", 3000);
      assert.equal(client.child.exitCode, 0);
      await sleep(1100);
      assert.equal(
        rio.child.exitCode,
        null,
        "external Rio survives client quit",
      );
      assert.equal(
        attempted.connections,
        0,
        "General made no Core connection/authentication/reconnect attempt",
      );
      await assertSocketRefused(`ws://127.0.0.1:${audioPort}`);
      console.log(
        "PASS production General startup with no Core token/process, zero Core control/state/audio attempts and no legacy PCM listener; Rio survives client quit",
      );
    }
  } catch (error) {
    testError = error;
  } finally {
    for (const cleanup of [
      () => client?.stop(),
      () => rio.stop(),
      () => new Promise<void>((resolve) => sentinel.close(() => resolve())),
      () => {
        if (
          (rio.child.exitCode === null && rio.child.signalCode === null) ||
          (client &&
            client.child.exitCode === null &&
            client.child.signalCode === null)
        )
          throw new Error(
            `retaining root for live General peer: ${sourceRoot}`,
          );
        rmSync(sourceRoot, { recursive: true, force: true });
      },
    ]) {
      try {
        await cleanup();
      } catch (error) {
        cleanupFailures.push(error);
      }
    }
  }
  if (testError || cleanupFailures.length)
    throw new AggregateError(
      [...(testError ? [testError] : []), ...cleanupFailures],
      "General startup or cleanup failed",
    );
}

async function trainingJourney(workerBinary: string) {
  const privateRoot = mkdtempSync("/private/tmp/kiki-training-");
  const fixture = createDeterministicTrainingFixture();
  const { provider, instructor: underlying } = fixture;
  let gateway!: NativeGateway;
  let worker: Peer | undefined;
  let dispatches = 0;
  let output: ReturnType<TrainingPlaybackProof["output"]> = null;
  let ended: string | null = null;
  const session = new ConversationSession(
    {
      sendToolRequest: async () => {
        dispatches++;
        throw new Error("Training attempted dispatch");
      },
    },
    {
      nativeTranscript: (...args) => gateway.nativeTranscript(...args),
      nativeAudio: (...args) => gateway.nativeAudio(...args),
      nativeOutputDone: (operationId, outputId, finalSamples) => {
        const turn = fixture.currentTurn;
        if (turn?.operationId === operationId)
          output = { turn, outputId, finalSamples };
        gateway.nativeOutputDone(operationId, outputId, finalSamples);
      },
      nativeInputAborted: (...args) => gateway.nativeInputAborted(...args),
      nativeOutputAborted: (...args) => gateway.nativeOutputAborted(...args),
      nativeOperationEnded: (operationId, reason) => {
        ended = reason;
        gateway.nativeOperationEnded(operationId, reason);
      },
      health: () => gateway.refreshStatus("provider_changed"),
    },
    10_000,
    "training",
  );
  gateway = new NativeGateway(
    privateRoot,
    session,
    provider,
    () => true,
    "training",
    binding(),
  );
  try {
    await gateway.listen();
    worker = new Peer(
      workerBinary,
      [
        "--ignored",
        "--exact",
        "client_transport::client_transport_offline_peer_driver::offline_native_peer_driver",
        "--nocapture",
      ],
      workerEnvironment(gateway, privateRoot),
    );
    const client = worker;
    const ready = (await client.event("ready")).snapshot;
    assert.equal(ready.conversation_mode, "training");
    assert.equal(ready.core_applicable, false);
    client.send({ op: "start" });
    const started = (await client.event("start")).snapshot;
    assert.equal(started.operation_active, true);
    let generation = started.operation_generation;
    assert.equal(
      underlying.nativeCommits,
      0,
      "Start must not request Instructor speech",
    );
    assert.equal(
      fixture.committedTurns,
      0,
      "Start must not commit a learner turn",
    );
    let committed = 0;
    const turn = async (
      text: string,
      expected: string,
      direction: SceneDirection,
      spoken = expected,
    ) => {
      fixture.setTurn(text, direction);
      client.send({ op: "press" });
      assert.equal((await client.event("press")).snapshot.ptt_pressed, true);
      client.send({ op: "samples", count: 967 });
      await client.event("samples");
      client.send({ op: "release" });
      await client.event("release");
      committed++;
      await until(
        () => fixture.committedTurns === committed,
        "Training shared transcript commit",
      );
      const turnId = fixture.currentTurn;
      assert.ok(turnId);
      if (direction.speaker === "instructor") {
        await until(
          () =>
            underlying.lastNativeTurn?.operationId === turnId.operationId &&
            underlying.lastNativeTurn?.utteranceId === turnId.utteranceId &&
            underlying.lastNativeTurn?.authorityEpoch === turnId.authorityEpoch,
          "Director-authorized Instructor speech",
        );
        assert.equal(underlying.nativeTexts.at(-1), text);
        const response = `training-${committed}-voice`;
        assert.equal(
          underlying.emitNativeResponse(turnId.operationId, response),
          true,
        );
        for (const name of [
          "training_turn",
          "training_progress",
          "intent_request",
        ]) {
          assert.equal(
            await underlying.proposeNative({
              operationId: turnId.operationId,
              responseId: response,
              callId: `${response}-${name}`,
              name,
              arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL" },
            }),
            null,
            "obsolete Training and DCS tools must remain disabled",
          );
        }
        underlying.emitNativeTranscript(
          turnId.operationId,
          response,
          "rio",
          spoken,
          true,
        );
        assert.equal(
          underlying.emitNativeAudio(
            turnId.operationId,
            response,
            response,
            0,
            0,
            Buffer.alloc(1920, 1),
          ),
          true,
        );
        assert.equal(
          underlying.emitNativeGenerationDone(turnId.operationId, response, {
            itemId: response,
            contentIndex: 0,
            finalSamples: 960,
          }),
          true,
        );
        assert.equal(
          underlying.emitNativeOutputDone(turnId.operationId, response, 960),
          true,
        );
      }
      await until(async () => {
        client.send({ op: "snapshot" });
        return (await client.event("snapshot")).snapshot.transcript.some(
          (line) => line.text.includes(expected),
        );
      }, "approved Training transcript");
      await waitForTrainingPlayback(client, {
        turn: turnId,
        generation,
        operation: () => session.nativeOperationId(),
        output: () => output,
        acknowledged: () => fixture.playbackTurn,
        ended: () => ended,
      });
    };
    const instructorDirection = (
      action: "brief" | "instructor",
    ): SceneDirection => ({
      action,
      speaker: "instructor",
      context: "Offline fixture direction",
      dialogue: "",
      slow: false,
    });
    const towerDirection = (
      action: "clearance" | "clarify" | "complete",
      dialogue: string,
    ): SceneDirection => ({
      action,
      speaker: "tower",
      context: "",
      dialogue,
      slow: false,
    });
    await turn(
      "Begin the drill",
      "You are Gunfighter",
      instructorDirection("brief"),
      LESSON.brief,
    );
    await turn(
      LESSON.initial,
      "Wind three zero zero",
      towerDirection("clearance", LESSON.clearance),
    );
    await turn(
      LESSON.readback.replace("heading zero four zero", ""),
      "Heading missing",
      towerDirection(
        "clarify",
        "Heading missing. Say heading zero four zero and repeat the complete readback.",
      ),
    );
    await turn(
      LESSON.readback,
      "Readback correct. Drill complete.",
      towerDirection("complete", "Readback correct. Drill complete."),
    );
    await turn("review", "Heading matched", instructorDirection("instructor"));
    client.send({ op: "end" });
    await client.event("end");
    client.send({ op: "start" });
    const restarted = (await client.event("start")).snapshot;
    assert.equal(restarted.operation_active, true);
    generation = restarted.operation_generation;
    ended = null;
    await turn(
      "review",
      "No attempt evaluated yet.",
      instructorDirection("instructor"),
    );
    assert.equal(dispatches, 0);
    client.send({ op: "quit" });
    await client.event("quit");
    await within(childExit(client.child), "Training client quit", 3000);
    assert.equal(
      client.child.exitCode,
      0,
      "Training Rust peer must exit cleanly",
    );
    console.log(
      "PASS Training actual Rust/Rio peers: mode, Core isolation, silent Start, PTT brief/call/correction/retry/review, measured fixture playback, End/fresh Start (no physical audio)",
    );
  } finally {
    if (worker && worker.child.exitCode === null) worker.child.kill("SIGKILL");
    if (worker)
      await within(
        childExit(worker.child),
        "Training peer cleanup",
        3000,
        false,
      );
    await gateway.close();
    await session.close();
    rmSync(privateRoot, { recursive: true, force: true });
  }
}

async function generalJourney(workerBinary: string) {
  const privateRoot = mkdtempSync("/private/tmp/kiki-general-");
  let worker: Peer | undefined;
  let gateway: NativeGateway | undefined;
  let session: ConversationSession | undefined;
  const provider = new DeterministicProvider(true);
  let testError: unknown;
  const cleanupFailures: unknown[] = [];
  let dispatches = 0;
  const cancelledResponses: string[] = [];
  const cancelResponse = provider.cancelNativeResponse.bind(provider);
  provider.cancelNativeResponse = (id) => {
    cancelledResponses.push(id);
    cancelResponse(id);
  };
  try {
    session = new ConversationSession(
      {
        sendToolRequest: async () => {
          dispatches++;
          throw new Error("General attempted domain dispatch");
        },
      },
      {
        nativeTranscript: (id, speaker, text, final) =>
          gateway?.nativeTranscript(id, speaker, text, final),
        nativeAudio: (id, output, start, pcm) =>
          gateway?.nativeAudio(id, output, start, pcm) ?? false,
        nativeOutputDone: (id, output, samples) =>
          gateway?.nativeOutputDone(id, output, samples),
        nativeInputAborted: (id, utterance, reason) =>
          gateway?.nativeInputAborted(id, utterance, reason),
        nativeOutputAborted: (id, output, reason) =>
          gateway?.nativeOutputAborted(id, output, reason),
        nativeOperationEnded: (id, reason) =>
          gateway?.nativeOperationEnded(id, reason),
        nativeOutcome: (record) => gateway?.nativeOutcome(record),
        health: () => gateway?.refreshStatus("provider_changed"),
      },
      10_000,
      "general",
    );
    gateway = new NativeGateway(
      privateRoot,
      session,
      provider,
      () => false,
      "general",
      binding(),
    );
    await gateway.listen();
    worker = new Peer(
      workerBinary,
      [
        "--ignored",
        "--exact",
        "client_transport::client_transport_offline_peer_driver::offline_native_peer_driver",
        "--nocapture",
      ],
      workerEnvironment(gateway, privateRoot),
    );
    let client = worker;
    const snapshot = async () => {
      client.send({ op: "snapshot" });
      return (await client.event("snapshot")).snapshot;
    };
    const media = async () => {
      client.send({ op: "media" });
      const event = await client.event("media");
      assert(event.media);
      return event.media;
    };
    const ready = (await client.event("ready")).snapshot;
    assert.equal(ready.conversation_mode, "general");
    assert.equal(ready.core_applicable, false);
    assert.equal(ready.core_ready, false);
    assert.equal(ready.operation_active, false);
    assert.equal((await media()).capturing, false);
    client.send({ op: "start" });
    const started = (await client.event("start")).snapshot;
    assert.equal(started.operation_active, true);
    assert.equal(started.provider_ready, true);
    assert.equal(
      (await media()).capturing,
      false,
      "Start never opens the microphone",
    );
    const operation = session.nativeOperationId();
    assert(operation);
    assert.deepEqual(provider.configuration?.tools, []);
    assert.match(
      provider.configuration?.instructions ?? "",
      /general conversation companion/,
    );
    assert.equal(provider.configuration?.profile?.language, "en");
    client.send({ op: "press" });
    assert.equal((await client.event("press")).snapshot.ptt_pressed, true);
    assert.equal((await media()).capturing, true);
    client.send({ op: "samples", count: 967 });
    await client.event("samples");
    client.send({ op: "release" });
    await client.event("release");
    await until(() => provider.nativeCommits === 1, "General PTT commit");
    assert.equal((await media()).capturing, false);
    assert.equal(
      provider.emitNativeResponse(operation, "general-response"),
      true,
    );
    assert.equal(
      provider.emitNativeTranscript(
        operation,
        "general-response",
        "rio",
        "Hello there",
        true,
      ),
      true,
    );
    await until(
      async () =>
        (await snapshot()).transcript.some((line) =>
          line.text.includes("Hello there"),
        ),
      "General transcript",
    );
    assert.equal(
      provider.emitNativeAudio(
        operation,
        "general-response",
        "general-item",
        0,
        0,
        Buffer.alloc(4000),
      ),
      true,
    );
    await until(
      async () => (await media()).output_active,
      "General fixture playback admitted",
    );
    client.send({ op: "drain", frames: 960 });
    await client.event("drain");
    await until(
      async () => (await media()).played_samples > 0,
      "measured fixture playback",
    );
    for (const name of ["execute_comm", "unknown_tool"]) {
      const result = await provider.proposeNative({
        operationId: operation,
        responseId: "general-response",
        callId: name,
        name,
        arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL" },
      });
      assert(result);
      assert.equal(JSON.parse(result.output).reason, "TOOLS_DISABLED");
    }
    client.send({ op: "press" });
    await client.event("press");
    assert.equal((await media()).output_active, false, "PTT interrupts output");
    await until(
      () => cancelledResponses.includes("general-response"),
      "interrupted response cancellation",
    );
    assert.equal(
      provider.emitNativeAudio(
        operation,
        "general-response",
        "general-item",
        0,
        2000,
        Buffer.alloc(100),
      ),
      false,
    );
    assert.equal(
      provider.emitNativeTranscript(
        operation,
        "general-response",
        "rio",
        "retired response",
        true,
      ),
      false,
    );
    client.send({ op: "samples", count: 480 });
    await client.event("samples");
    client.send({ op: "release" });
    await client.event("release");
    await until(
      () => provider.nativeCommits === 2,
      "interrupted turn commits once",
    );
    client.send({ op: "end" });
    assert.equal((await client.event("end")).snapshot.operation_active, false);
    await until(
      () => session?.nativeOperationId() === null,
      "General End retires authority",
    );
    assert.equal((await media()).capturing, false);
    assert.equal((await media()).output_active, false);
    assert.equal(
      provider.emitNativeResponse(operation, "late-after-end"),
      false,
    );
    client.send({ op: "start" });
    const fresh = (await client.event("start")).snapshot;
    assert(fresh.operation_generation > started.operation_generation);
    const nextOperation = session.nativeOperationId();
    assert(nextOperation && nextOperation !== operation);
    assert.equal(
      provider.emitNativeTranscript(
        operation,
        null,
        "pilot",
        "retired input",
        true,
      ),
      false,
    );
    assert.equal((await media()).capturing, false);
    assert.equal(provider.nativeCommits, 2, "fresh Start replays no input");
    client.send({ op: "press" });
    await client.event("press");
    client.send({ op: "samples", count: 480 });
    await client.event("samples");
    client.send({ op: "release" });
    await client.event("release");
    await until(() => provider.nativeCommits === 3, "fresh operation turn");
    assert.equal(
      provider.emitNativeResponse(nextOperation, "fresh-response"),
      true,
    );
    assert.equal(
      provider.emitNativeTranscript(
        nextOperation,
        "fresh-response",
        "rio",
        "Fresh conversation",
        true,
      ),
      true,
    );
    await until(
      async () =>
        (await snapshot()).transcript.some((line) =>
          line.text.includes("Fresh conversation"),
        ),
      "fresh operation transcript",
    );
    assert.equal(
      provider.emitNativeGenerationDone(nextOperation, "fresh-response"),
      true,
    );
    client.send({ op: "press" });
    await client.event("press");
    client.send({ op: "samples", count: 480 });
    await client.event("samples");
    assert.equal(
      (await media()).capturing,
      true,
      "unreleased speech remains locally owned",
    );
    await until(
      () => provider.nativeInput.length === 1,
      "client streams a complete frame while PTT remains held",
    );
    assert.equal(provider.nativeInput[0].length, 960);
    assert.equal(provider.nativeCommits, 3, "held audio cannot commit");
    provider.fail();
    await until(
      async () => !(await snapshot()).operation_active,
      "provider loss stops operation",
    );
    assert.equal((await media()).capturing, false);
    await until(
      () => provider.nativeInput.length === 0,
      "provider loss discards buffered speech",
    );
    client.send({ op: "end" });
    await client.event("end");
    await provider.connect();
    gateway.refreshStatus("provider_restored");
    assert.equal(
      (await snapshot()).operation_active,
      false,
      "provider recovery cannot resume",
    );
    assert.equal(
      provider.nativeCommits,
      3,
      "provider failure discards uncommitted speech",
    );
    await until(async () => {
      const state = await snapshot();
      return state.authorized && state.input_ready && state.output_ready;
    }, "provider recovery attachment readiness");
    client.send({ op: "start" });
    await client.event("start");
    client.send({ op: "press" });
    await client.event("press");
    client.send({ op: "samples", count: 480 });
    await client.event("samples");
    assert.equal(
      (await media()).capturing,
      true,
      "unreleased speech remains locally owned",
    );
    await until(
      () => provider.nativeInput.length === 1,
      "client streams a complete frame while PTT remains held",
    );
    assert.equal(provider.nativeInput[0].length, 960);
    assert.equal(provider.nativeCommits, 3, "held audio cannot commit");
    client.send({ op: "input_fault" });
    await client.event("input_fault");
    await until(
      async () => !(await snapshot()).input_ready,
      "local media fault revokes readiness",
    );
    assert.equal((await media()).capturing, false);
    await until(
      () => provider.nativeInput.length === 0,
      "media loss discards buffered speech",
    );
    assert.equal(provider.nativeCommits, 3, "media fault never commits speech");
    client.send({ op: "end" });
    await client.event("end");
    await until(
      () => session?.nativeOperationId() === null,
      "End after media fault",
    );
    client.send({ op: "start_async" });
    await client.event("start_async");
    client.send({ op: "start_result" });
    assert.equal(
      (await client.event("start_result")).accepted,
      false,
      "unready media denies fresh Start",
    );
    // A failed device owner requires an explicit app restart; reconnect alone
    // must not silently replace it or resume speech.
    await client.stop();
    worker = new Peer(
      workerBinary,
      [
        "--ignored",
        "--exact",
        "client_transport::client_transport_offline_peer_driver::offline_native_peer_driver",
        "--nocapture",
      ],
      workerEnvironment(gateway, privateRoot),
    );
    client = worker;
    assert.equal(
      (await client.event("ready")).snapshot.operation_active,
      false,
    );
    assert.equal(provider.nativeCommits, 3);
    client.send({ op: "start" });
    await client.event("start");
    client.send({ op: "press" });
    await client.event("press");
    client.send({ op: "samples", count: 480 });
    await client.event("samples");
    assert.equal(
      (await media()).capturing,
      true,
      "unreleased speech remains locally owned",
    );
    await until(
      () => provider.nativeInput.length === 1,
      "client streams a complete frame while PTT remains held",
    );
    assert.equal(provider.nativeInput[0].length, 960);
    assert.equal(provider.nativeCommits, 3, "held audio cannot commit");
    assert.equal((await snapshot()).operation_active, true);
    const lostOperation = session.nativeOperationId();
    assert(lostOperation, "Rio loss targets the active Session operation");
    const reconnectPort = gateway.address?.port;
    await gateway.close();
    gateway = undefined;
    assert.equal(
      session.nativeOperationId(),
      null,
      "Rio loss retires Session authority",
    );
    await until(
      async () => !(await snapshot()).authorized,
      "Rio absence clears authority",
    );
    assert.match((await snapshot()).recovery, /Rio/);
    // Media inspection waits for the worker to finish local retirement.
    assert.equal((await media()).capturing, false);
    assert.equal((await media()).output_active, false);
    assert.equal((await snapshot()).operation_active, false);
    assert.equal(
      provider.nativeInput.length,
      0,
      "Rio loss discards buffered speech",
    );
    assert.equal(provider.nativeCommits, 3, "Rio loss does not commit speech");
    gateway = new NativeGateway(
      privateRoot,
      session,
      provider,
      () => false,
      "general",
      binding(reconnectPort),
    );
    await gateway.listen();
    await until(
      async () => (await snapshot()).recovery.includes("Start is available"),
      "Rio reattach and media recovery",
    );
    assert.equal(
      (await snapshot()).operation_active,
      false,
      "reattachment cannot resume",
    );
    assert.equal(session.nativeOperationId(), null, "reattachment stays idle");
    assert.equal((await media()).capturing, false);
    assert.equal((await media()).output_active, false);
    assert.equal(provider.nativeCommits, 3);
    client.send({ op: "start" });
    assert.equal((await client.event("start")).snapshot.operation_active, true);
    const recoveredOperation = session.nativeOperationId();
    assert(
      recoveredOperation && recoveredOperation !== lostOperation,
      "explicit recovery creates a distinct Session operation",
    );
    assert.equal((await media()).capturing, false);
    assert.equal((await media()).output_active, false);
    assert.equal(provider.nativeCommits, 3);
    assert.equal(
      provider.emitNativeResponse(lostOperation, "late-after-recovery"),
      false,
    );
    assert.equal(
      provider.emitNativeAudio(
        lostOperation,
        "late-after-recovery",
        "lost-item",
        0,
        0,
        Buffer.alloc(4000),
      ),
      false,
    );
    assert.equal(session.nativeOperationId(), recoveredOperation);
    assert.equal((await snapshot()).operation_active, true);
    assert.equal((await media()).capturing, false);
    assert.equal((await media()).output_active, false);
    assert.equal(provider.nativeInput.length, 0);
    assert.equal(provider.nativeCommits, 3, "lost operation replays no speech");
    assert.equal(dispatches, 0);
    // Only a new committed turn may authorize this response after reconnect.
    client.send({ op: "press" });
    await client.event("press");
    client.send({ op: "samples", count: 480 });
    await client.event("samples");
    client.send({ op: "release" });
    await client.event("release");
    await until(
      () => provider.nativeCommits === 4,
      "fresh playback turn commit",
    );
    assert.equal(
      provider.emitNativeResponse(recoveredOperation, "lost-playback"),
      true,
    );
    assert.equal(
      provider.emitNativeAudio(
        recoveredOperation,
        "lost-playback",
        "lost-playback-item",
        0,
        0,
        Buffer.alloc(4000),
      ),
      true,
    );
    await until(
      async () => (await media()).output_active,
      "playback active before transport loss",
    );
    await gateway.close();
    gateway = undefined;
    await until(
      async () => !(await snapshot()).authorized,
      "transport loss during playback clears authority",
    );
    assert.equal((await media()).output_active, false);
    assert.equal((await snapshot()).operation_active, false);
    assert.equal(session.nativeOperationId(), null);
    assert.equal(
      provider.emitNativeResponse(recoveredOperation, "late-playback"),
      false,
      "lost playback cannot recover its old authority",
    );
    client.send({ op: "end" });
    await client.event("end");
    client.send({ op: "quit" });
    await client.event("quit");
    await within(childExit(client.child), "General journey client quit", 3000);
    assert.equal(
      client.child.exitCode,
      0,
      "General Rust peer must exit cleanly",
    );
    console.log(
      "PASS Core-free General actual Rust/Rio gateway/session: mode, PTT, fixture playback, interruption, End/fresh Start, stale fencing, provider/media/Rio loss and explicit recovery without replay (no physical audio)",
    );
  } catch (error) {
    testError = error;
  } finally {
    for (const cleanup of [
      () => worker?.stop(),
      () => gateway?.close(),
      () => session?.close(),
      () => {
        if (
          worker &&
          worker.child.exitCode === null &&
          worker.child.signalCode === null
        )
          throw new Error(
            `retaining root for live General client: ${privateRoot}`,
          );
        rmSync(privateRoot, { recursive: true, force: true });
      },
    ]) {
      try {
        await cleanup();
      } catch (error) {
        cleanupFailures.push(error);
      }
    }
  }
  if (testError || cleanupFailures.length)
    throw new AggregateError(
      [...(testError ? [testError] : []), ...cleanupFailures],
      "General journey or cleanup failed",
    );
}

async function main() {
  if (process.platform !== "darwin" || process.arch !== "arm64")
    throw new Error(
      "full native-client qualification requires Apple Silicon macOS",
    );
  console.log(
    `Qualifying actual Rust/Rio peers over ${tcp ? "TCP loopback" : "private Unix"} (fixture audio only)`,
  );
  const workerBinary = builtBinary(
    [
      "test",
      "-p",
      "kiki-desktop",
      "--bin",
      "kiki-desktop",
      "--no-default-features",
      "--no-run",
    ],
    "kiki-desktop",
  );
  await generalProductionStartup(workerBinary);
  await generalProductionStartup(workerBinary, "training");
  await trainingJourney(workerBinary);
  await generalJourney(workerBinary);
  if (process.argv.includes("--general-only")) return;
  const coreBinary = builtBinary(
    ["build", "-p", "kiki-headless", "--no-default-features"],
    "kiki-headless",
  );
  if (
    !path.isAbsolute(workerBinary) ||
    !existsSync(workerBinary) ||
    !statSync(workerBinary).isFile()
  )
    throw new Error("built kiki-desktop test executable is missing");
  if (!existsSync(coreBinary) || !statSync(coreBinary).isFile())
    throw new Error(`built headless simulation missing: ${coreBinary}`);
  const wsPort = await port();
  const httpPort = await port();
  const privateRoot = mkdtempSync("/private/tmp/kiki-native-");
  const stateUrl = `http://127.0.0.1:${httpPort}`;
  const core = new Peer(coreBinary, ["--simulate", "ready"], {
    KIKI_DATA_DIR: privateRoot,
    KIKI_IPC_TOKEN: token,
    CORE_WS_PORT: String(wsPort),
    CORE_HTTP_PORT: String(httpPort),
    CORE_ENABLE_CAPABILITY_STREAM: "true",
  });
  let worker: Peer | undefined;
  let gateway: NativeGateway | undefined;
  let session: ConversationSession | undefined;
  let coordinator: RioCoordinator | undefined;
  let state: CoreStateClient | undefined;
  let testError: unknown;
  const cleanupFailures: unknown[] = [];
  try {
    await until(() => health(stateUrl), `Core readiness: ${core.diagnostic}`);
    const coreCoordinator = new RioCoordinator(`ws://127.0.0.1:${wsPort}`, {
      token,
      requestTimeoutMs: 500,
    });
    coordinator = coreCoordinator;
    const coreState = new CoreStateClient(stateUrl, { token });
    state = coreState;
    const provider = new DeterministicProvider(true);
    const conversation = new ConversationSession(
      {
        sendToolRequest: (intent, args, hooks) =>
          coreState.isSynchronized()
            ? coreCoordinator.sendToolRequest(intent, args, hooks)
            : Promise.resolve({
                version: CONTRACT_VERSION,
                executed: false,
                blocked_reason: "CORE_UNAVAILABLE" as const,
              }),
      },
      {
        nativeTranscript: (id, speaker, text, final) =>
          gateway?.nativeTranscript(id, speaker, text, final),
        nativeAudio: (id, outputId, start, pcm) =>
          gateway?.nativeAudio(id, outputId, start, pcm) ?? false,
        nativeOutputDone: (id, outputId, samples) =>
          gateway?.nativeOutputDone(id, outputId, samples),
        nativeInputAborted: (id, utterance, reason) =>
          gateway?.nativeInputAborted(id, utterance, reason),
        nativeOutputAborted: (id, outputId, reason) =>
          gateway?.nativeOutputAborted(id, outputId, reason),
        nativeOperationEnded: (id, reason) =>
          gateway?.nativeOperationEnded(id, reason),
        nativeOutcome: (record) => gateway?.nativeOutcome(record),
      },
    );
    session = conversation;
    coreCoordinator.onConnectionChanged((ready) => {
      coreState.disconnect();
      if (ready) coreState.connect();
      gateway?.refreshStatus("core_changed");
    });
    coreState.onStateChanged((snapshot) => {
      conversation.updateState(buildStateContextPrompt(snapshot));
      gateway?.refreshStatus("core_changed");
    });
    await coreCoordinator.connectToCore();
    await until(() => coreState.isSynchronized(), "Core state sync");
    gateway = new NativeGateway(
      privateRoot,
      conversation,
      provider,
      () => coreCoordinator.isReady() && coreState.isSynchronized(),
      "dcs",
      binding(),
    );
    await gateway.listen();
    worker = new Peer(
      workerBinary,
      [
        "--ignored",
        "--exact",
        "client_transport::client_transport_offline_peer_driver::offline_native_peer_driver",
        "--nocapture",
      ],
      workerEnvironment(gateway, privateRoot),
    );
    const ready = await worker.event("ready");
    assert.equal(ready.snapshot.operation_active, false);
    assert.equal(ready.snapshot.conversation_mode, "dcs");
    assert.equal(ready.snapshot.core_applicable, true);
    worker.send({ op: "start" });
    const started = await worker.event("start");
    assert.equal(started.snapshot.operation_active, true);
    const operation = session.nativeOperationId();
    assert(operation);
    worker.send({ op: "press" });
    await worker.event("press");
    worker.send({ op: "samples", count: 967 });
    await worker.event("samples");
    worker.send({ op: "release" });
    await worker.event("release");
    await until(() => provider.nativeCommits === 1, "admitted release");
    assert.equal(provider.emitNativeResponse(operation, "response-1"), true);
    const result = await provider.proposeNative({
      operationId: operation,
      responseId: "response-1",
      callId: "recorded",
      name: "execute_comm",
      arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL", recipient: "Texaco" },
    });
    assert(result);
    assert.equal(JSON.parse(result.output).success, true);
    const invalid = await provider.proposeNative({
      operationId: operation,
      responseId: "response-1",
      callId: "invalid-intent",
      name: "execute_comm",
      arguments: { intent: "NOT_A_REAL_INTENT" },
    });
    assert(invalid);
    assert.equal(JSON.parse(invalid.output).success, false);
    const rejected = await provider.proposeNative({
      operationId: operation,
      responseId: "response-1",
      callId: "core-reject",
      name: "execute_comm",
      arguments: {
        intent: "COMMS.TANKER_REQUEST_REFUEL",
        recipient: "Unknown",
      },
    });
    assert(rejected);
    assert.equal(JSON.parse(rejected.output).success, false);
    assert.equal(
      (core.diagnostic.match(/SIMULATION executed #/g) ?? []).length,
      1,
      "only Core-validated action was recorded",
    );
    let observed: PeerEvent | undefined;
    for (let attempt = 0; attempt < 100; attempt++) {
      worker.send({ op: "snapshot" });
      observed = await worker.event("snapshot");
      if (observed.snapshot.observed_actions.length >= 2) break;
      await sleep(20);
    }
    assert(
      observed && observed.snapshot.observed_actions.length >= 2,
      "Rust worker did not observe both Core outcomes",
    );
    assert.match(
      JSON.stringify(observed.snapshot.observed_actions),
      /executed COMMS.TANKER_REQUEST_REFUEL/,
    );
    assert.match(
      JSON.stringify(observed.snapshot.observed_actions),
      /rejected COMMS.TANKER_REQUEST_REFUEL/,
    );
    assert.equal(
      provider.emitNativeAudio(
        operation,
        "response-1",
        "audio-item",
        0,
        0,
        Buffer.alloc(80_000),
      ),
      true,
    );
    assert.equal(
      provider.emitNativeAudio(
        operation,
        "response-1",
        "audio-item",
        0,
        40_000,
        Buffer.alloc(80_000),
      ),
      true,
    );
    const endStarted = Date.now();
    worker.send({ op: "end" });
    assert.equal((await worker.event("end")).snapshot.operation_active, false);
    assert(Date.now() - endStarted < 3000, "End exceeded media-pressure bound");
    assert.equal(
      await health(stateUrl),
      true,
      "external Core survives client End",
    );
    assert.equal(
      coordinator.isReady(),
      true,
      "external Rio control survives client End",
    );
    worker.send({ op: "start" });
    assert.equal((await worker.event("start")).snapshot.operation_active, true);
    worker.send({ op: "end" });
    await worker.event("end");
    const stalled = new DeterministicProvider(true);
    const realConnect = stalled.connect.bind(stalled);
    let releaseConnect!: () => void;
    stalled.connect = () =>
      new Promise<void>((resolve) => {
        releaseConnect = () => {
          void realConnect().then(resolve);
        };
      });
    gateway.setProvider(stalled);
    worker.send({ op: "start_async" });
    await worker.event("start_async");
    await until(
      () => stalled.configuration !== null,
      "pending Start reached Rio",
    );
    worker.send({ op: "end" });
    await worker.event("end");
    worker.send({ op: "start_result" });
    assert.equal((await worker.event("start_result")).accepted, false);
    releaseConnect();
    await sleep(30);
    assert.equal(
      session.nativeOperationId(),
      null,
      "late setup did not regain authority",
    );
    const slow = new DeterministicProvider(true);
    const slowConnect = slow.connect.bind(slow);
    let releaseSlow!: () => void;
    slow.connect = () =>
      new Promise<void>((resolve) => {
        releaseSlow = () => {
          void slowConnect().then(resolve);
        };
      });
    gateway.setProvider(slow);
    worker.send({ op: "start_async" });
    await worker.event("start_async");
    await until(() => slow.configuration !== null, "timeout Start reached Rio");
    const timeoutStarted = Date.now();
    worker.send({ op: "start_result" });
    const setupTimeout = await worker.event("start_result", () => true, 11_500);
    assert.equal(setupTimeout.accepted, false);
    assert.equal(
      setupTimeout.snapshot.authorized,
      true,
      "Rio setup rejection must preserve the attachment, not use the client timeout",
    );
    assert.match(
      setupTimeout.snapshot.recovery,
      /^Rio provider unavailable \(provider_unavailable\)/,
      "Start must settle from the actual gateway rejection",
    );
    assert(
      Date.now() - timeoutStarted >= 9_000,
      "Start timeout fired before production deadline",
    );
    releaseSlow();
    await sleep(30);
    assert.equal(
      session.nativeOperationId(),
      null,
      "timed-out setup did not regain authority",
    );
    worker.send({ op: "quit" });
    await worker.event("quit");
    await within(childExit(worker.child), "client quit", 3000);
    assert.equal(worker.child.exitCode, 0);
    assert.equal(
      await health(stateUrl),
      true,
      "external Core survives client quit",
    );
    await gateway.close();
    gateway = undefined;
    await session.close();
    session = undefined;
    state.disconnect();
    coordinator.disconnect();
    await productionSourceRace(
      workerBinary,
      `ws://127.0.0.1:${wsPort}`,
      stateUrl,
    );
    console.log(
      "PASS actual Rust worker, Rio gateway/session/coordinator/state and authenticated simulated Core",
    );
  } catch (error) {
    testError = error;
  } finally {
    for (const cleanup of [
      () => worker?.stop(),
      () => gateway?.close(),
      () => session?.close(),
      () => state?.disconnect(),
      () => coordinator?.disconnect(),
      () => core.stop(),
      () => {
        if (core.child.exitCode === null && core.child.signalCode === null)
          throw new Error(
            `retaining private root for live Core child: ${privateRoot}`,
          );
        rmSync(privateRoot, { recursive: true, force: true });
      },
    ])
      try {
        await cleanup();
      } catch (error) {
        cleanupFailures.push(error);
      }
  }
  if (testError && cleanupFailures.length)
    throw new AggregateError(
      [testError, ...cleanupFailures],
      "native test and cleanup failed",
    );
  if (testError) throw testError;
  if (cleanupFailures.length)
    throw new AggregateError(cleanupFailures, "native test cleanup failed");
}
const cancel = (signal: NodeJS.Signals) => {
  process.exitCode = 1;
  cancellation.abort(new Error(`offline qualification cancelled by ${signal}`));
};
export function runOfflineNative() {
  process.on("SIGINT", cancel);
  process.on("SIGTERM", cancel);
  return main()
    .catch((error) => {
      console.error(error);
      process.exitCode = 1;
    })
    .finally(() => {
      process.off("SIGINT", cancel);
      process.off("SIGTERM", cancel);
    });
}
if (require.main === module) void runOfflineNative();

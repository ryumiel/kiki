/** Offline native boundary: the Rust test worker, Rio owners, and simulated Core. */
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
import { CONTRACT_VERSION } from "../../src/contracts/index";
import { DeterministicProvider } from "../../src/conversation/deterministic";
import { ConversationSession } from "../../src/conversation/session";
import { RioCoordinator } from "../../src/coordinator/coordinator";
import {
  buildStateContextPrompt,
  CoreStateClient,
} from "../../src/core/state-client";
import { NativeGateway } from "../../src/transport/native-gateway";

const root = path.resolve(__dirname, "../../..");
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
      "native composition has no legacy PCM listener",
      1000,
    );
    assert.equal(
      result,
      "refused",
      "native composition allocated legacy PCM ingress",
    );
  } finally {
    socket.terminate();
  }
}
type PeerEvent = {
  event: string;
  accepted?: boolean;
  snapshot: ClientSnapshot;
};
class Peer {
  readonly child: ChildProcessWithoutNullStreams;
  readonly events: PeerEvent[] = [];
  private partial = "";
  diagnostic = "";
  private spawnError: Error | null = null;
  constructor(
    command: string,
    args: string[],
    env: NodeJS.ProcessEnv,
    cwd = root,
  ) {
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
      this.diagnostic = `${this.diagnostic}${data}`.slice(-4096);
    });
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
      if (found >= 0) return this.events.splice(found, 1)[0];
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

function builtBinary(args: string[], expected: string): string {
  const result = spawnSync("cargo", [...args, "--message-format=json"], {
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
      CARGO_BUILD_JOBS: "2",
    },
    encoding: "utf8",
    timeout: 600_000,
    maxBuffer: 64 * 1024 * 1024,
  });
  if (result.error || result.status !== 0)
    throw new Error(
      `${expected} build failed: ${String(result.error ?? result.stderr).slice(-4096)}`,
    );
  const artifacts = result.stdout.split("\n").flatMap((line) => {
    try {
      const value = JSON.parse(line);
      return value.executable && value.target?.name === expected
        ? [value.executable as string]
        : [];
    } catch {
      return [];
    }
  });
  const binary = artifacts.at(-1);
  if (!binary || !path.isAbsolute(binary) || !existsSync(binary))
    throw new Error(`${expected} build emitted no executable artifact`);
  return binary;
}

async function productionSourceRace(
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
  const rio = new Peer(
    process.execPath,
    ["-r", "ts-node/register", "src/index.ts"],
    {
      KIKI_DATA_DIR: sourceRoot,
      KIKI_IPC_TOKEN: token,
      RIO_CLOUD_SOURCE: "native_client",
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
    await until(
      () => existsSync(endpoint),
      `production native endpoint: ${rio.diagnostic}`,
    );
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
      "native composition connected Core audio",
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

async function main() {
  if (process.platform !== "darwin" || process.arch !== "arm64")
    throw new Error(
      "full native-client qualification requires Apple Silicon macOS",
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
      {
        KIKI_NATIVE_ENDPOINT: gateway.path,
        KIKI_DATA_DIR: privateRoot,
      },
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
    assert.equal(
      setupTimeout.snapshot.recovery,
      "Rio not_ready: provider_unavailable",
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
process.on("SIGINT", cancel);
process.on("SIGTERM", cancel);
void main()
  .catch((error) => {
    console.error(error);
    process.exitCode = 1;
  })
  .finally(() => {
    process.off("SIGINT", cancel);
    process.off("SIGTERM", cancel);
  });

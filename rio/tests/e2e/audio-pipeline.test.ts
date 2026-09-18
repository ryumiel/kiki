import { EventEmitter } from "node:events";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { WebSocketServer } from "ws";
import {
  encodeBinaryAudioFrame,
  MSG_TYPE_AUDIO_CAPTURE,
} from "../../src/transport/binary-audio";

type OutboundEvent = { type: string; [key: string]: unknown };

class ControlledProviderSocket extends EventEmitter {
  readyState = 0;
  readonly events: OutboundEvent[] = [];

  open(): void {
    this.readyState = 1;
    this.emit("open");
  }

  send(data: unknown): void {
    if (typeof data === "string")
      this.events.push(JSON.parse(data) as OutboundEvent);
  }

  close(): void {
    this.readyState = 3;
    this.emit("close", 1000, Buffer.alloc(0));
  }

  terminate(): void {
    this.close();
  }
}

const fixture = vi.hoisted(() => ({
  audioServer: null as WebSocketServer | null,
  providerSocket: null as ControlledProviderSocket | null,
  clients: new Set<import("ws").default>(),
  statuses: [] as string[],
}));

vi.mock("ws", async (importOriginal) => {
  const actual = await importOriginal<typeof import("ws")>();

  const FixtureWebSocket = Object.assign(
    function FixtureWebSocket(address: string | URL) {
      if (String(address) === "wss://api.x.ai/v1/realtime") {
        const socket = new ControlledProviderSocket();
        fixture.providerSocket = socket;
        return socket;
      }
      return new actual.default(address);
    },
    { OPEN: actual.default.OPEN },
  );

  return { ...actual, default: FixtureWebSocket };
});

vi.mock("../../src/transport/audio-ws", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("../../src/transport/audio-ws")>();
  return {
    ...actual,
    startAudioServer: (
      options: Parameters<typeof actual.startAudioServer>[0],
    ) => {
      const server = actual.startAudioServer(options);
      fixture.audioServer = server;
      return server;
    },
  };
});

vi.mock("../../src/transport/token", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../src/transport/token")>()),
  loadIpcToken: () => "audio-fixture-token",
}));

vi.mock("../../src/transport/ws", () => ({
  startRioServer: () => ({ clients: new Set(), close: vi.fn() }),
}));

vi.mock("../../src/coordinator/coordinator", () => ({
  RioCoordinator: class {
    sendRioStatus(status: string) {
      fixture.statuses.push(status);
    }
    sendTranscript = vi.fn();
    onConnectionChanged = vi.fn();
    onFatalLatch = vi.fn();
    connectToCore = vi.fn(async () => {});
    disconnect = vi.fn();
    sendAudioResponseBinary = vi.fn();
  },
}));

vi.mock("../../src/core/state-client", () => ({
  buildStateContextPrompt: () => "fixture state",
  CoreStateClient: class {
    onStateChanged = vi.fn();
    getState = () => null;
    disconnect = vi.fn();
    isSynchronized = () => false;
    connect = vi.fn();
  },
}));

const originalEnvironment = { ...process.env };
const originalSignals = new Map(
  (["SIGINT", "SIGTERM"] as const).map((signal) => [
    signal,
    process.listeners(signal),
  ]),
);
let dataDir = "";

beforeEach(async () => {
  dataDir = await mkdtemp(join(tmpdir(), "kiki-audio-pipeline-"));
  Object.assign(process.env, {
    AUDIO_WS_PORT: "0",
    CORE_BIND_ADDR: "127.0.0.1",
    KIKI_DATA_DIR: dataDir,
    RIO_PROVIDER: "grok",
    XAI_API_KEY: "fixture-only-key",
  });
  fixture.audioServer = null;
  fixture.providerSocket = null;
  fixture.clients.clear();
  fixture.statuses.length = 0;
});

afterEach(async () => {
  for (const client of fixture.clients) client.terminate();
  fixture.clients.clear();
  if (fixture.audioServer) {
    for (const client of fixture.audioServer.clients) client.terminate();
    await new Promise<void>((resolveClose, rejectClose) =>
      fixture.audioServer?.close((error) =>
        error ? rejectClose(error) : resolveClose(),
      ),
    );
  }
  fixture.providerSocket?.removeAllListeners();
  for (const [signal, listeners] of originalSignals)
    for (const listener of process.listeners(signal))
      if (!listeners.includes(listener))
        process.removeListener(signal, listener);
  for (const key of Object.keys(process.env))
    if (!(key in originalEnvironment)) delete process.env[key];
  Object.assign(process.env, originalEnvironment);
  await rm(dataDir, { recursive: true, force: true });
  vi.resetModules();
});

async function loadActualEntrypoint(): Promise<{
  url: string;
  provider: ControlledProviderSocket;
}> {
  await import("../../src/index");
  await vi.waitFor(() => expect(fixture.audioServer).not.toBeNull());
  await vi.waitFor(() => expect(fixture.providerSocket).not.toBeNull());
  const server = fixture.audioServer;
  const provider = fixture.providerSocket;
  if (!server || !provider) throw new Error("Audio fixture did not start");
  await new Promise<void>((resolveListening, rejectListening) => {
    if (server.address()) return resolveListening();
    server.once("listening", resolveListening);
    server.once("error", rejectListening);
  });
  const address = server.address();
  if (!address || typeof address === "string")
    throw new Error("Audio fixture server did not bind a TCP port");
  return {
    url: `ws://127.0.0.1:${address.port}/audio?token=audio-fixture-token`,
    provider,
  };
}

async function openClient(url: string): Promise<import("ws").default> {
  const actual = await vi.importActual<typeof import("ws")>("ws");
  return new Promise((resolveClient, rejectClient) => {
    const client = new actual.default(url);
    fixture.clients.add(client);
    client.once("open", () => resolveClient(client));
    client.once("error", rejectClient);
  });
}

function send(
  client: import("ws").default,
  payload: string | Buffer,
): Promise<void> {
  return new Promise((resolveSend, rejectSend) =>
    client.send(payload, (error) =>
      error ? rejectSend(error) : resolveSend(),
    ),
  );
}

async function connectAndWaitForClose(url: string): Promise<number> {
  const actual = await vi.importActual<typeof import("ws")>("ws");
  return new Promise((resolveClose, rejectClose) => {
    const client = new actual.default(url);
    fixture.clients.add(client);
    client.once("close", (code) => resolveClose(code));
    client.once("error", rejectClose);
  });
}

async function processingBarrier(): Promise<void> {
  await new Promise<void>((resolveTick) => setImmediate(resolveTick));
  await new Promise<void>((resolveTick) => setImmediate(resolveTick));
}

function pttStart(): string {
  return JSON.stringify({
    type: "ptt_start",
    session_id: 42,
    ptt_start_ms: Date.now(),
    ptt_channel: {
      channel: "TX4",
      radio_name: null,
      frequency_mhz: null,
      recipient: "Kiki",
      recipient_type: "SystemAgent",
      recipient_category: "System",
    },
  });
}

const frame = (payload: Buffer, final: boolean) =>
  encodeBinaryAudioFrame(MSG_TYPE_AUDIO_CAPTURE, 24_000, final, payload);

function eventsOf(
  type: string,
  provider: ControlledProviderSocket,
): OutboundEvent[] {
  return provider.events.filter((event) => event.type === type);
}

function completeResponse(provider: ControlledProviderSocket): void {
  provider.emit(
    "message",
    Buffer.from(
      JSON.stringify({
        type: "response.done",
        response: { status: "completed" },
      }),
    ),
  );
}

test("actual authenticated audio ingress composes session and provider wire events", async () => {
  const { url, provider } = await loadActualEntrypoint();
  const preReady = await openClient(url);
  await send(preReady, pttStart());
  await send(preReady, frame(Buffer.from([0xaa, 0xbb]), true));
  await processingBarrier();
  expect(eventsOf("input_audio_buffer.append", provider)).toHaveLength(0);

  provider.open();
  await vi.waitFor(() =>
    expect(eventsOf("session.update", provider)).toHaveLength(2),
  );
  const fullInitialization = eventsOf("session.update", provider).filter(
    (event) =>
      Array.isArray(
        (event.session as { tools?: unknown[] } | undefined)?.tools,
      ),
  );
  expect(fullInitialization).toHaveLength(1);

  const client = await openClient(url);
  await send(client, pttStart());
  await vi.waitFor(() =>
    expect(eventsOf("session.update", provider)).toHaveLength(3),
  );
  const contextBeforeAudio = eventsOf("session.update", provider).length;
  const first = Buffer.from([0x01, 0x02, 0x03, 0x04]);
  const second = Buffer.from([0x05, 0x06]);
  await send(client, frame(first, false));
  await send(client, frame(second, false));
  await send(client, frame(Buffer.alloc(0), true));
  await vi.waitFor(() =>
    expect(eventsOf("response.create", provider)).toHaveLength(1),
  );

  expect(
    eventsOf("input_audio_buffer.append", provider).map((event) => event.audio),
  ).toEqual([first.toString("base64"), second.toString("base64")]);
  expect(eventsOf("input_audio_buffer.commit", provider)).toHaveLength(1);
  expect(eventsOf("response.create", provider)).toHaveLength(1);
  expect(eventsOf("session.update", provider)).toHaveLength(contextBeforeAudio);
  expect(eventsOf("session.update", provider).at(-1)?.session).toMatchObject({
    instructions: expect.stringContaining("Pilot is speaking directly to you"),
  });

  completeResponse(provider);
  const fallback = await openClient(url);
  await send(
    fallback,
    JSON.stringify({
      type: "fallback_audio",
      session_id: "fallback-42",
      recipient_class: "Tanker",
    }),
  );
  const fallbackBytes = Buffer.from([0x09, 0x08]);
  await send(fallback, frame(fallbackBytes, false));
  await send(fallback, frame(Buffer.alloc(0), true));
  await vi.waitFor(() =>
    expect(eventsOf("response.create", provider)).toHaveLength(2),
  );
  expect(eventsOf("input_audio_buffer.append", provider).at(-1)?.audio).toBe(
    fallbackBytes.toString("base64"),
  );
  expect(eventsOf("input_audio_buffer.commit", provider)).toHaveLength(2);
  expect(eventsOf("response.create", provider)).toHaveLength(2);
  expect(eventsOf("session.update", provider).at(-1)?.session).toMatchObject({
    instructions: expect.stringContaining("Vosk local speech recognition"),
  });
});

test("actual audio ingress rejects unauthorized and malformed input without provider audio", async () => {
  const { url, provider } = await loadActualEntrypoint();
  provider.open();
  await vi.waitFor(() =>
    expect(eventsOf("session.update", provider)).toHaveLength(2),
  );

  await expect(
    connectAndWaitForClose(url.replace("?token=audio-fixture-token", "")),
  ).resolves.toBe(1008);
  await expect(
    connectAndWaitForClose(url.replace("audio-fixture-token", "wrong-token")),
  ).resolves.toBe(1008);

  const client = await openClient(url);
  const eventCount = provider.events.length;
  await send(client, "{not-json");
  await send(
    client,
    JSON.stringify({ type: "audio", audio: [1, 2], is_last: true }),
  );
  await send(client, Buffer.from([MSG_TYPE_AUDIO_CAPTURE, 0x01, 0x02]));
  await processingBarrier();
  expect(provider.events).toHaveLength(eventCount);
});

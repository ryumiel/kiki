import { EventEmitter, once } from "node:events";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { WebSocketServer } from "ws";
import type { ConversationSession } from "../../src/conversation/session";
import type { OwnedAudioEvent } from "../../src/coordinator/owned-audio";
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
    if (typeof data === "string") {
      const event = JSON.parse(data) as OutboundEvent;
      this.events.push(event);
      if (event.type === "session.update") {
        const session = event.session as Record<string, unknown>;
        if (session.audio)
          void Promise.resolve().then(() =>
            this.emit(
              "message",
              Buffer.from(
                JSON.stringify({
                  type: "session.updated",
                  session: { model: "grok-voice-3.0", ...session },
                }),
              ),
            ),
          );
      }
    }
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
  conversation: null as ConversationSession | null,
  clients: new Set<import("ws").default>(),
  statuses: [] as string[],
  outputFrames: [] as Buffer[],
  outputFinals: 0,
  runtimeId: "runtime-1" as string | null,
  outputToken: null as string | null,
  ownedEvent: (_event: OwnedAudioEvent) => {},
  transcripts: [] as string[],
}));
const providerSockets = new EventEmitter();

vi.mock("ws", async (importOriginal) => {
  const actual = await importOriginal<typeof import("ws")>();

  const FixtureWebSocket = Object.assign(
    function FixtureWebSocket(address: string | URL) {
      if (String(address).startsWith("wss://api.x.ai/v1/realtime")) {
        const socket = new ControlledProviderSocket();
        fixture.providerSocket = socket;
        providerSockets.emit("created", socket);
        return socket;
      }
      return new actual.default(address);
    },
    { OPEN: actual.default.OPEN },
  );

  return { ...actual, default: FixtureWebSocket };
});

vi.mock("../../src/transport/reconnect-backoff", async (importOriginal) => {
  const actual =
    await importOriginal<
      typeof import("../../src/transport/reconnect-backoff")
    >();
  class ImmediateReconnectBackoff extends actual.ReconnectBackoff {
    constructor(
      options?: ConstructorParameters<typeof actual.ReconnectBackoff>[0],
    ) {
      // Backoff duration and jitter are covered by the scheduler unit tests.
      // Keep this retry asynchronous and leave actual socket timers alone.
      super({ ...options, baseMs: 0 });
    }
  }
  return { ...actual, ReconnectBackoff: ImmediateReconnectBackoff };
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

vi.mock("../../src/conversation/session", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("../../src/conversation/session")>();

  class CapturedConversationSession extends actual.ConversationSession {
    constructor(
      ...args: ConstructorParameters<typeof actual.ConversationSession>
    ) {
      super(...args);
      fixture.conversation = this;
    }
  }

  return { ...actual, ConversationSession: CapturedConversationSession };
});

vi.mock("../../src/coordinator/coordinator", () => ({
  RioCoordinator: class {
    sendRioStatus(status: string) {
      fixture.statuses.push(status);
    }
    sendTranscript(text: string) {
      fixture.transcripts.push(text);
    }
    get audioConnectionId() {
      return fixture.runtimeId;
    }
    onOwnedAudioEvent(callback: (event: OwnedAudioEvent) => void) {
      fixture.ownedEvent = callback;
    }
    onConnectionChanged = vi.fn();
    onFatalLatch = vi.fn();
    getCapabilityHints = () => ({ stale: true, entries: [] });
    connectToCore = vi.fn(async () => {});
    disconnect = vi.fn();
    beginAudio = vi.fn((token: string) => {
      fixture.outputToken = token;
      return true;
    });
    appendAudio = vi.fn((_token: string, bytes: Buffer) =>
      fixture.outputFrames.push(Buffer.from(bytes)),
    );
    finishAudio = vi.fn(() => {
      ++fixture.outputFinals;
    });
    abortAudio = vi.fn();
    retireAudio = vi.fn();
  },
}));

vi.mock("../../src/core/state-client", () => ({
  buildStateContextPrompt: () => "fixture state",
  CoreStateClient: class {
    onStateChanged = vi.fn();
    onConnectionChanged = vi.fn();
    onFrame = vi.fn();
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
  fixture.conversation = null;
  fixture.clients.clear();
  fixture.statuses.length = 0;
  fixture.outputFrames.length = 0;
  fixture.outputFinals = 0;
  fixture.runtimeId = "runtime-1";
  fixture.outputToken = null;
  fixture.transcripts.length = 0;
});

afterEach(async () => {
  if (fixture.conversation) await fixture.conversation.close();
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

async function waitForProviderReplacement(
  previous: ControlledProviderSocket,
): Promise<ControlledProviderSocket> {
  const current = fixture.providerSocket;
  if (current && current !== previous) return current;
  const [replacement] = await once(providerSockets, "created", {
    signal: AbortSignal.timeout(6_000),
  });
  return replacement;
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

function processingBarrier(
  client: import("ws").default,
  label: string,
): Promise<void> {
  return new Promise((resolve, reject) => {
    const timeout = setTimeout(() => {
      client.removeListener("pong", onPong);
      client.removeListener("error", onError);
      reject(
        new Error(`Timed out waiting for audio processing barrier: ${label}`),
      );
    }, 1_000);
    const onPong = () => {
      clearTimeout(timeout);
      client.removeListener("error", onError);
      resolve();
    };
    const onError = (error: Error) => {
      clearTimeout(timeout);
      client.removeListener("pong", onPong);
      reject(error);
    };
    client.once("pong", onPong);
    client.once("error", onError);
    try {
      client.ping();
    } catch (error) {
      onError(error instanceof Error ? error : new Error(String(error)));
    }
  });
}

function pttStart(sessionId = 42): string {
  return JSON.stringify({
    type: "ptt_start",
    session_id: sessionId,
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

function audioEventTypesSince(
  provider: ControlledProviderSocket,
  start: number,
): string[] {
  return provider.events
    .slice(start)
    .map((event) => event.type)
    .filter(
      (type) =>
        type.startsWith("input_audio_buffer.") || type === "response.create",
    );
}

function completeResponse(provider: ControlledProviderSocket): void {
  const id = `audio-response-${eventsOf("response.create", provider).length}`;
  provider.emit(
    "message",
    Buffer.from(JSON.stringify({ type: "response.created", response: { id } })),
  );
  provider.emit(
    "message",
    Buffer.from(
      JSON.stringify({
        type: "response.done",
        response: { id, status: "completed" },
      }),
    ),
  );
  if (fixture.runtimeId && fixture.outputToken)
    fixture.ownedEvent({
      type: "terminal",
      connectionId: fixture.runtimeId,
      token: fixture.outputToken,
      outcome: "drained",
      reason: "completed",
    });
}

test("actual authenticated audio ingress composes session and provider wire events", async () => {
  const { url, provider } = await loadActualEntrypoint();
  const preReady = await openClient(url);
  await send(preReady, pttStart());
  await send(preReady, frame(Buffer.from([0xaa, 0xbb]), true));
  await processingBarrier(preReady, "pre-ready turn");
  expect(audioEventTypesSince(provider, 0)).toEqual([]);

  provider.open();
  await processingBarrier(
    preReady,
    "pre-ready replay after provider readiness",
  );
  expect(audioEventTypesSince(provider, 0)).toEqual([]);
  await vi.waitFor(() =>
    expect(eventsOf("session.update", provider)).toHaveLength(1),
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
  await processingBarrier(
    client,
    "PTT metadata captured without configuring provider",
  );
  expect(eventsOf("session.update", provider)).toHaveLength(1);
  const contextBeforeAudio = eventsOf("session.update", provider).length;
  const validTurnStart = provider.events.length;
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
  expect(audioEventTypesSince(provider, validTurnStart)).toEqual([
    "input_audio_buffer.append",
    "input_audio_buffer.append",
    "input_audio_buffer.commit",
    "response.create",
  ]);
  expect(eventsOf("session.update", provider)).toHaveLength(
    contextBeforeAudio + 1,
  );
  const submittedEvents = provider.events.slice(validTurnStart);
  expect(
    submittedEvents.findIndex((event) => event.type === "session.update"),
  ).toBeLessThan(
    submittedEvents.findIndex(
      (event) => event.type === "input_audio_buffer.commit",
    ),
  );
  expect(eventsOf("session.update", provider).at(-1)?.session).toMatchObject({
    instructions: expect.stringContaining("Pilot is speaking directly to you"),
  });

  completeResponse(provider);
  const fallbackTurnStart = provider.events.length;
  const fallback = await openClient(url);
  await send(
    fallback,
    JSON.stringify({
      type: "fallback_audio",
      session_id: "00000000-0000-4000-8000-000000000042",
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
  expect(audioEventTypesSince(provider, fallbackTurnStart)).toEqual([
    "input_audio_buffer.append",
    "input_audio_buffer.commit",
    "response.create",
  ]);
  expect(eventsOf("session.update", provider).at(-1)?.session).toMatchObject({
    instructions: expect.stringContaining("Local speech recognition"),
  });
  completeResponse(provider);
});

test("actual audio ingress rejects unauthorized and malformed input without provider audio", async () => {
  const { url, provider } = await loadActualEntrypoint();
  provider.open();
  await vi.waitFor(() =>
    expect(eventsOf("session.update", provider)).toHaveLength(1),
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
  await processingBarrier(client, "invalid audio inputs");
  expect(provider.events).toHaveLength(eventCount);
});

test.each([
  "0",
  "500",
])("legacy startup applies RIO_AUDIO_PREBUFFER_MS=%s to actual provider output", async (value) => {
  process.env.RIO_AUDIO_PREBUFFER_MS = value;
  const { url, provider } = await loadActualEntrypoint();
  provider.open();
  await vi.waitFor(() =>
    expect(eventsOf("session.update", provider)).toHaveLength(1),
  );
  const client = await openClient(url);
  await send(client, pttStart());
  await send(client, frame(Buffer.from([1, 2]), true));
  await vi.waitFor(() =>
    expect(eventsOf("response.create", provider)).toHaveLength(1),
  );
  const id = "prebuffer-response";
  const receive = (event: object) =>
    provider.emit("message", Buffer.from(JSON.stringify(event)));
  receive({ type: "response.created", response: { id } });
  const pcm = Buffer.alloc(1000, 7);
  receive({
    type: "response.output_audio.delta",
    response_id: id,
    delta: pcm.toString("base64"),
  });
  expect(fixture.outputFrames.length).toBe(value === "0" ? 1 : 0);
  receive({ type: "response.output_audio.done", response_id: id });
  receive({ type: "response.done", response: { id, status: "completed" } });
  expect(Buffer.concat(fixture.outputFrames)).toEqual(pcm);
  expect(fixture.outputFinals).toBe(1);
});

test.each([
  "release first",
  "acknowledgement first",
  "loss before terminal",
  "unknown playback",
  "overlapping playback",
  "conversation replacement immediately after ack",
  "conversation replacement after continuation",
  "response replacement immediately after ack",
  "response replacement after continuation",
] as const)("actual SystemAgent ingress retires a playing Grok reply with %s", async (order) => {
  const { url, provider } = await loadActualEntrypoint();
  provider.open();
  await vi.waitFor(() =>
    expect(fixture.transcripts).toContain("Voice connection restored."),
  );
  const session = fixture.conversation;
  if (!session) throw new Error("Missing conversation fixture");
  const receive = (event: object) =>
    provider.emit("message", Buffer.from(JSON.stringify(event)));
  const first = await openClient(url);
  await send(first, pttStart(1));
  await send(first, frame(Buffer.from([1, 2]), true));
  await vi.waitFor(() =>
    expect(eventsOf("response.create", provider)).toHaveLength(1),
  );
  receive({ type: "response.created", response: { id: "reply-1" } });
  receive({
    type: "response.output_audio.delta",
    response_id: "reply-1",
    item_id: "audio-1",
    content_index: 0,
    delta: Buffer.alloc(28_800).toString("base64"),
  });
  expect(fixture.outputFrames.length).toBeGreaterThan(0);
  const connectionId = fixture.runtimeId;
  const token = fixture.outputToken;
  if (!connectionId || !token) throw new Error("Missing admitted output");
  if (order === "overlapping playback")
    session.integrationOutputStarted(connectionId, "earlier-output");

  const second = await openClient(url);
  await send(second, pttStart(2));
  await send(second, frame(Buffer.from([3, 4]), false));
  await processingBarrier(second, "interrupting press");
  expect(eventsOf("response.cancel", provider)).toEqual([
    { type: "response.cancel", response_id: "reply-1" },
  ]);
  expect(eventsOf("input_audio_buffer.append", provider)).toHaveLength(1);
  const release = async () => {
    await send(second, frame(Buffer.from([5, 6]), true));
    const closed = once(second, "close");
    second.close();
    await closed;
  };
  const ack = {
    type: "conversation.item.truncated",
    item_id: "audio-1",
    content_index: 0,
    audio_end_ms: 120,
  };
  if (order === "loss before terminal") {
    fixture.runtimeId = null;
    fixture.ownedEvent({ type: "lost", connectionId });
  }
  if (order !== "loss before terminal")
    fixture.ownedEvent({
      type: "terminal",
      connectionId,
      token,
      outcome: "aborted",
      reason: "interrupted",
      ...(order === "unknown playback" ? {} : { playedSamples: 2880 }),
    });
  receive({
    type: "response.done",
    response: { id: "reply-1", status: "cancelled" },
  });

  if (
    order === "loss before terminal" ||
    order === "unknown playback" ||
    order === "overlapping playback"
  ) {
    await release();
    expect(eventsOf("conversation.item.truncate", provider)).toHaveLength(0);
    expect(eventsOf("input_audio_buffer.commit", provider)).toHaveLength(1);
    const replacement = await waitForProviderReplacement(provider);
    replacement.open();
    await vi.waitFor(() =>
      expect(
        fixture.transcripts.filter(
          (text) => text === "Voice connection restored.",
        ),
      ).toHaveLength(2),
    );
    expect(fixture.transcripts).toContain(
      "Voice conversation reset. Previous conversation context was lost.",
    );
    if (order === "loss before terminal") {
      fixture.runtimeId = "runtime-2";
      fixture.ownedEvent({ type: "ready", connectionId: fixture.runtimeId });
    }
    receive(ack);
    expect(eventsOf("input_audio_buffer.commit", replacement)).toHaveLength(0);
    const fresh = await openClient(url);
    await send(fresh, pttStart(3));
    await send(fresh, frame(Buffer.from([7, 8]), true));
    await vi.waitFor(() =>
      expect(eventsOf("input_audio_buffer.commit", replacement)).toHaveLength(
        1,
      ),
    );
    expect(
      eventsOf("input_audio_buffer.append", replacement).map(
        (event) => event.audio,
      ),
    ).toEqual(["Bwg="]);
    return;
  }

  await vi.waitFor(() =>
    expect(eventsOf("conversation.item.truncate", provider)).toEqual([
      { ...ack, type: "conversation.item.truncate" },
    ]),
  );
  if (order === "release first") await release();
  receive({ ...ack, item_id: "wrong" });
  await Promise.resolve();
  expect(eventsOf("input_audio_buffer.commit", provider)).toHaveLength(1);
  receive(ack);
  if (order.includes("replacement")) {
    if (order.endsWith("after continuation"))
      await processingBarrier(second, "retirement continuation");
    receive({
      type: order.startsWith("conversation")
        ? "conversation.item.added"
        : "response.output_item.added",
      response_id: "reply-1",
      item: { id: "audio-2", type: "message", role: "assistant" },
    });
    await release();
    expect(eventsOf("input_audio_buffer.append", provider)).toHaveLength(1);
    expect(eventsOf("input_audio_buffer.commit", provider)).toHaveLength(1);
    const replacement = await waitForProviderReplacement(provider);
    replacement.open();
    await vi.waitFor(() =>
      expect(
        fixture.transcripts.filter(
          (text) => text === "Voice connection restored.",
        ),
      ).toHaveLength(2),
    );
    expect(fixture.transcripts).toContain(
      "Voice conversation reset. Previous conversation context was lost.",
    );
    expect(eventsOf("input_audio_buffer.commit", replacement)).toHaveLength(0);
    const fresh = await openClient(url);
    await send(fresh, pttStart(3));
    await send(fresh, frame(Buffer.from([7, 8]), true));
    await vi.waitFor(() =>
      expect(eventsOf("input_audio_buffer.commit", replacement)).toHaveLength(
        1,
      ),
    );
    expect(
      eventsOf("input_audio_buffer.append", replacement).map(
        (event) => event.audio,
      ),
    ).toEqual(["Bwg="]);
    return;
  }
  if (order === "acknowledgement first") {
    await Promise.resolve();
    expect(eventsOf("input_audio_buffer.commit", provider)).toHaveLength(1);
    await release();
  }
  await vi.waitFor(() =>
    expect(eventsOf("input_audio_buffer.commit", provider)).toHaveLength(2),
  );
  expect(fixture.providerSocket).toBe(provider);
  expect(
    eventsOf("input_audio_buffer.append", provider)
      .slice(1)
      .map((event) => event.audio),
  ).toEqual(["AwQ=", "BQY="]);
}, 12_000);

test.each([
  "capture close after ack",
  "empty release after ack",
  "empty release before ack",
] as const)("abandoned retirement recovers fresh after %s", async (abandonment) => {
  const { url, provider } = await loadActualEntrypoint();
  provider.open();
  await vi.waitFor(() =>
    expect(fixture.transcripts).toContain("Voice connection restored."),
  );
  const receive = (event: object) =>
    provider.emit("message", Buffer.from(JSON.stringify(event)));
  const first = await openClient(url);
  await send(first, pttStart(1));
  await send(first, frame(Buffer.from([1, 2]), true));
  await vi.waitFor(() =>
    expect(eventsOf("response.create", provider)).toHaveLength(1),
  );
  receive({ type: "response.created", response: { id: "reply-1" } });
  receive({
    type: "response.output_audio.delta",
    response_id: "reply-1",
    item_id: "audio-1",
    content_index: 0,
    delta: Buffer.alloc(28800).toString("base64"),
  });
  const connectionId = fixture.runtimeId;
  const token = fixture.outputToken;
  if (!connectionId || !token) throw new Error("Missing admitted output");
  const second = await openClient(url);
  await send(second, pttStart(2));
  if (abandonment === "capture close after ack")
    await send(second, frame(Buffer.from([3, 4]), false));
  await processingBarrier(second, "retirement press");
  fixture.ownedEvent({
    type: "terminal",
    connectionId,
    token,
    outcome: "aborted",
    reason: "interrupted",
    playedSamples: 2880,
  });
  receive({
    type: "response.done",
    response: { id: "reply-1", status: "cancelled" },
  });
  const ack = {
    type: "conversation.item.truncated",
    item_id: "audio-1",
    content_index: 0,
    audio_end_ms: 120,
  };
  await vi.waitFor(() =>
    expect(eventsOf("conversation.item.truncate", provider)).toContainEqual({
      ...ack,
      type: "conversation.item.truncate",
    }),
  );
  if (abandonment === "empty release before ack") {
    await send(second, frame(Buffer.alloc(0), true));
    await processingBarrier(second, "empty release");
  }
  receive(ack);
  if (abandonment !== "empty release before ack") {
    await processingBarrier(second, "ack continuation");
    if (abandonment === "capture close after ack") {
      const closed = once(second, "close");
      second.close();
      await closed;
    } else {
      await send(second, frame(Buffer.alloc(0), true));
      await processingBarrier(second, "empty release");
    }
  }
  receive({
    type: "conversation.item.added",
    item: { id: "audio-2", type: "message", role: "assistant" },
  });
  const replacement = await waitForProviderReplacement(provider);
  expect(eventsOf("input_audio_buffer.commit", provider)).toHaveLength(1);
  expect(eventsOf("input_audio_buffer.append", provider)).toHaveLength(1);
  replacement.open();
  await vi.waitFor(() =>
    expect(
      fixture.transcripts.filter(
        (text) => text === "Voice connection restored.",
      ),
    ).toHaveLength(2),
  );
  const fresh = await openClient(url);
  await send(fresh, pttStart(3));
  await send(fresh, frame(Buffer.from([7, 8]), true));
  await vi.waitFor(() =>
    expect(eventsOf("input_audio_buffer.commit", replacement)).toHaveLength(1),
  );
  expect(
    eventsOf("input_audio_buffer.append", replacement).map(
      (event) => event.audio,
    ),
  ).toEqual(["Bwg="]);
  expect(eventsOf("input_audio_buffer.commit", provider)).toHaveLength(1);
}, 12000);

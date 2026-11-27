import { once } from "node:events";
import { realpathSync } from "node:fs";
import { chmod, mkdtemp, rm, writeFile } from "node:fs/promises";
import { createServer, request as httpRequest } from "node:http";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import WebSocket, { WebSocketServer } from "ws";
import { CONTRACT_VERSION } from "../contracts/index";
import { RioCoordinator } from "../coordinator/coordinator";
import { configuredProvider } from "./config";
import { OpenAIProvider, type OpenAITransportFixture } from "./openai";
import * as credentials from "./openai-credentials";
import { OpenAIIntegrationProvider } from "./openai-integration";
import { createRetirement, RETIREMENT_ACK_MS } from "./openai-retirement";
import { PcmOutput } from "./pcm-output";
import {
  GENERAL_CONVERSATION_INSTRUCTIONS,
  INITIAL_AIRBRIDGE_PROFILE,
} from "./policy";
import { type ConversationObserver, ConversationSession } from "./session";
import type { ToolDispatcher } from "./tools";
import { CONVERSATION_TOOLS } from "./tools";
import { LESSON } from "./training-drill";

const { playbackCases } =
  require("../../tests/fixtures/playback-checkpoints.ts") as {
    playbackCases: { known: { samples: number; endMs: number }; unknown: null };
  };

const timingLog = vi.hoisted(() => vi.fn());
vi.mock("../logging", () => ({
  createLogger: () => ({
    debug: timingLog,
    info: vi.fn(),
    warn: vi.fn(),
    error: vi.fn(),
    fatal: vi.fn(),
  }),
}));

const cleanup: Array<() => Promise<void>> = [];
const onDarwin = it.skipIf(process.platform !== "darwin");

it("withdraws transient query items on the next bound baseline without clearing discussion", () => {
  const provider = new OpenAIProvider("unused-offline-fixture");
  const sent: Array<{ type: string; item_id?: string }> = [];
  Reflect.set(
    provider,
    "send",
    (_connection: unknown, event: { type: string; item_id?: string }) =>
      sent.push(event),
  );
  const connection = {
    ready: true,
    bound: "op",
    queryItems: new Set(["query-call-item", "query-result-item"]),
    contextUpdates: [],
    alive: true,
  };
  Reflect.set(provider, "active", connection);
  Reflect.set(provider, "config", {
    instructions: "Current baseline only",
    tools: [],
    profile: INITIAL_AIRBRIDGE_PROFILE,
  });
  const binding = {
    core_instance_id: "core",
    mission_id: "mission",
    generation: 1,
    player_revision: 1,
  };
  provider.updateContext({
    channel: null,
    binding,
    state: "new baseline",
    readOnlyTools: [
      {
        type: "function",
        name: "query_cockpit",
        description: "read",
        parameters: { type: "object", properties: {} },
      },
    ],
  });
  expect(sent.slice(0, 2)).toEqual([
    { type: "conversation.item.delete", item_id: "query-call-item" },
    { type: "conversation.item.delete", item_id: "query-result-item" },
  ]);
  expect(sent[2].type).toBe("session.update");
  expect(Reflect.get(sent[2], "session").tools[0].name).toBe("query_cockpit");
  const rejected = vi.fn();
  Reflect.set(provider, "fail", rejected);
  Reflect.get(provider, "receive").call(
    provider,
    connection,
    Buffer.from(
      JSON.stringify({
        type: "session.updated",
        session: Reflect.get(sent[2], "session"),
      }),
    ),
  );
  expect(rejected).not.toHaveBeenCalled();
  expect(connection.contextUpdates).toHaveLength(0);
  expect(connection.queryItems.size).toBe(0);
  provider.updateContext({ channel: null, binding, state: "another baseline" });
  expect(
    sent.filter((e) => e.type === "conversation.item.delete"),
  ).toHaveLength(2);
});

it("synthetic media deadlines bound lateness while preserving PCM", () => {
  // Exercise the production drain without sockets, credentials, or wall time.
  // Lateness is injected at every dispatch; it is not an observed device trace.
  const pcm = Buffer.alloc(480 * 50 * 2);
  for (let sample = 0; sample < pcm.length / 2; sample++)
    pcm.writeInt16LE(1 + (sample % 30_000), sample * 2);
  function deliver(
    chunkSamples: number,
    latenessMs: number,
    handlerMs: number,
  ) {
    let now = 0;
    const timers: Array<{ due: number; dispatch: () => void }> = [];
    const frames: Array<{ at: number; start: number; pcm: Buffer }> = [];
    const provider = new OpenAIProvider("unused-offline-fixture");
    provider.onNativeAudio((event) => {
      frames.push({ at: now, start: event.startSample, pcm: event.pcm });
      now += handlerMs;
      return true;
    });
    provider.onNativeOutputDone(() => true);
    const queue: Buffer[] = [];
    for (let sample = 0; sample < pcm.length / 2; sample += chunkSamples)
      queue.push(pcm.subarray(sample * 2, (sample + chunkSamples) * 2));
    const output = {
      responseId: "r1",
      itemId: "item",
      contentIndex: 0,
      samples: pcm.length / 2,
      delivered: 0,
      queue,
      queuedBytes: pcm.length,
      finalReceived: true,
      finalEmitted: false,
      generationDone: false,
      generationEmitted: false,
      timer: null,
    };
    const clock = vi.spyOn(performance, "now").mockImplementation(() => now);
    const timer = vi.spyOn(globalThis, "setTimeout").mockImplementation(((
      dispatch: () => void,
      delay: number,
    ) => {
      timers.push({ due: now + delay, dispatch });
      return {} as ReturnType<typeof setTimeout>;
    }) as typeof setTimeout);
    try {
      Reflect.get(provider, "drain").call(provider, {
        alive: true,
        bound: "op",
        output,
      });
      // Stop after the last audio packet; final notification is outside this
      // producer-rate fixture's scope.
      while (frames.length < 50) {
        const next = timers.shift();
        if (!next)
          throw new Error("drain stopped before all PCM was delivered");
        now = next.due + latenessMs;
        next.dispatch();
      }
      expect(Buffer.concat(frames.map((frame) => frame.pcm))).toEqual(pcm);
      expect(frames.map((frame) => frame.start)).toEqual(
        Array.from({ length: 50 }, (_, index) => index * 480),
      );
      expect(output.queuedBytes).toBe(0);
      return frames.map((frame) => frame.at);
    } finally {
      timer.mockRestore();
      clock.mockRestore();
    }
  }
  const nominal = deliver(480, 0, 0);
  expect(deliver(48, 0, 0)).toEqual(nominal);
  const smallDelay = deliver(480, 2, 0);
  const delayed = deliver(48, 20, 0);
  const handlerWork = deliver(480, 0, 2);
  expect(nominal).toEqual(Array.from({ length: 50 }, (_, i) => (i + 1) * 20));
  expect(smallDelay).toEqual(
    Array.from({ length: 50 }, (_, i) => (i + 1) * 20 + 2),
  );
  expect(handlerWork).toEqual(nominal);
  const severe = deliver(48, 200, 0);
  for (let i = 0; i < severe.length; i += 2) {
    expect(severe[i + 1]).toBe(severe[i]);
    if (i > 0) expect(severe[i] - severe[i - 1]).toBe(220);
  }
  expect(delayed[49] - nominal[49]).toBeLessThanOrEqual(20);
  expect(smallDelay[49] - nominal[49]).toBe(2);
});

it("resets pacing debt on starvation and fences canceled or replaced dispatches", () => {
  let now = 0;
  const clock = vi.spyOn(performance, "now").mockImplementation(() => now);
  const timers: Array<{ due: number; dispatch: () => void }> = [];
  const timer = vi.spyOn(globalThis, "setTimeout").mockImplementation(((
    dispatch: () => void,
    delay: number,
  ) => {
    timers.push({ due: now + delay, dispatch });
    return {} as ReturnType<typeof setTimeout>;
  }) as typeof setTimeout);
  const provider = new OpenAIProvider("unused-offline-fixture");
  const output = {
    responseId: "r1",
    itemId: "item",
    contentIndex: 0,
    samples: 1440,
    delivered: 0,
    queue: [Buffer.alloc(960, 1)],
    queuedBytes: 960,
    finalReceived: false,
    finalEmitted: false,
    generationDone: false,
    generationEmitted: false,
    timer: null,
    deadline: null,
    pacingRetired: false,
  };
  const conn = { alive: true, bound: "op", output };
  const emitted: number[] = [];
  provider.onNativeAudio(() => {
    emitted.push(now);
    Reflect.get(provider, "drain").call(provider, conn);
    return true;
  });
  const drain = () => Reflect.get(provider, "drain").call(provider, conn);
  try {
    drain();
    now = 22;
    timers.shift()!.dispatch();
    expect(emitted).toEqual([22]);
    expect(output.deadline).toBeNull();
    now = 1000;
    output.queue.push(Buffer.alloc(96, 2));
    output.queuedBytes = 96;
    drain();
    expect(timers).toHaveLength(0);
    output.queue.push(Buffer.alloc(1824, 3));
    output.queuedBytes += 1824;
    drain();
    expect(timers[0].due).toBe(1020);
    // Cancellation within the first catch-up emission revokes the next frame.
    provider.onNativeAudio(() => {
      emitted.push(now);
      output.pacingRetired = true;
      return true;
    });
    now = 1200;
    timers.shift()!.dispatch();
    expect(emitted).toEqual([22, 1200]);
    expect(output.delivered).toBe(960);
    expect(timers).toHaveLength(0);
    output.pacingRetired = false;
    drain();
    const stale = timers.shift()!;
    conn.output = { ...output, responseId: "r2" };
    now = stale.due;
    stale.dispatch();
    expect(emitted).toEqual([22, 1200]);
  } finally {
    timer.mockRestore();
    clock.mockRestore();
  }
});

afterEach(async () => {
  for (const fn of cleanup.splice(0).reverse()) await fn();
  timingLog.mockReset();
});

async function fixture(
  mint: object = {
    value: "fake-ephemeral",
    expires_at: Math.floor(Date.now() / 1000) + 60,
  },
  mintStatus = 200,
  mintDelayMs = 0,
  mintPadding = 0,
) {
  const privateRoot = process.platform === "win32" ? homedir() : tmpdir();
  const dir = await mkdtemp(join(realpathSync(privateRoot), "kiki-openai-"));
  await chmod(dir, 0o700);
  const path = join(dir, "auth.json");
  await writeFile(
    path,
    JSON.stringify({
      tokens: { access_token: "fake-access", refresh_token: "never" },
    }),
    { mode: 0o600 },
  );
  cleanup.push(() => rm(dir, { recursive: true, force: true }));
  const requests: Array<{ url: string; headers: object; body: string }> = [];
  const server = createServer((req, res) => {
    let body = "";
    req.on("data", (chunk) => {
      body += chunk;
    });
    req.on("end", () => {
      requests.push({ url: req.url ?? "", headers: req.headers, body });
      res.writeHead(mintStatus, {
        "Content-Type": "application/json",
        ...(mintStatus === 302
          ? { Location: "https://elsewhere.invalid" }
          : {}),
      });
      setTimeout(
        () => res.end(`${JSON.stringify(mint)}${" ".repeat(mintPadding)}`),
        mintDelayMs,
      );
    });
  });
  const wss = new WebSocketServer({ noServer: true });
  const sockets: WebSocket[] = [];
  const upgrades: Array<{ url: string; protocol: string }> = [];
  server.on("upgrade", (req, socket, head) => {
    upgrades.push({
      url: req.url ?? "",
      protocol: req.headers["sec-websocket-protocol"] ?? "",
    });
    wss.handleUpgrade(req, socket, head, (ws) => {
      sockets.push(ws);
      wss.emit("connection", ws, req);
    });
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const port = (server.address() as { port: number }).port;
  cleanup.push(async () => {
    for (const socket of sockets) socket.terminate();
    await new Promise<void>((resolve) => wss.close(() => resolve()));
    await new Promise<void>((resolve) => server.close(() => resolve()));
  });
  const transport: OpenAITransportFixture = {
    request: (url, options, callback) => {
      expect(url).toBe("https://api.openai.com/v1/realtime/client_secrets");
      return httpRequest(`http://127.0.0.1:${port}/mint`, options, callback);
    },
    websocket: (url, protocols, options) => {
      expect(url).toBe(
        "wss://api.openai.com/v1/realtime?model=gpt-realtime-2.1",
      );
      expect(protocols).toEqual([
        "realtime",
        "openai-insecure-api-key.fake-ephemeral",
      ]);
      expect(options.maxPayload).toBe(65_536);
      return new WebSocket(
        `ws://127.0.0.1:${port}/realtime`,
        protocols,
        options,
      );
    },
  };
  const provider = new OpenAIProvider(path, transport);
  provider.configure({
    instructions: "test instructions",
    tools: CONVERSATION_TOOLS,
    profile: INITIAL_AIRBRIDGE_PROFILE,
  });
  const received: object[] = [];
  const receivedBySocket: object[][] = [];
  wss.on("connection", (socket) => {
    const messages: object[] = [];
    receivedBySocket.push(messages);
    socket.on("message", (raw) => {
      const event = JSON.parse(raw.toString());
      received.push(event);
      messages.push(event);
    });
  });
  return {
    path,
    transport,
    provider,
    requests,
    upgrades,
    sockets,
    received,
    receivedBySocket,
    send: (event: object) => sockets[0]!.send(JSON.stringify(event)),
    sendOn: (index: number, event: object) =>
      sockets[index]!.send(JSON.stringify(event)),
  };
}

it.each([
  "matched",
  "abandoned",
  "unknown",
  "missing",
  "mismatched",
  "stale-item",
  "replacement-before-ack",
  "conversation-replacement-after-ack",
  "response-replacement-after-ack",
] as const)("settles OpenAI Integration input with %s playback evidence", async (evidence) => {
  const credential = vi
    .spyOn(credentials, "readAccessToken")
    .mockResolvedValue("fake-access");
  cleanup.push(async () => {
    credential.mockRestore();
  });
  const f = await fixture();
  const provider = new OpenAIIntegrationProvider(f.path, f.transport);
  const transcript = vi.fn();
  const session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    { transcript },
  );
  cleanup.push(() => session.close());
  session.enableIntegrationRetirement();
  session.setIntegrationConnection("runtime-1");
  const delivered = vi.fn();
  const output = new PcmOutput(
    {
      begin: (token) => {
        session.integrationOutputStarted("runtime-1", token);
        return true;
      },
      data: (token, bytes) => {
        session.integrationOutputSubmitted(token, bytes.length / 2);
        delivered(token, bytes);
      },
      final: () => {},
      abort: () => {},
    },
    0,
  );
  provider.pcm.onRequest((token) => output.request(token));
  provider.pcm.onAudio((base64, token) =>
    output.append(token, Buffer.from(base64, "base64")),
  );
  provider.pcm.onAudioDone((token) => output.finish(token));
  provider.pcm.onGenerationDone((token, result) =>
    output.generationDone(token, result),
  );

  const accepts = async (attachment: number) => {
    await vi.waitFor(
      () =>
        expect(f.receivedBySocket[attachment]?.[0]).toMatchObject({
          type: "session.update",
          session: {
            audio: {
              input: {
                turn_detection: null,
                transcription: { model: "gpt-4o-mini-transcribe" },
              },
            },
          },
        }),
      // Recovery can begin only after the provider's acknowledgement deadline.
      { timeout: 4000 },
    );
    f.sendOn(attachment, {
      type: "session.updated",
      session: (f.receivedBySocket[attachment][0] as { session: object })
        .session,
    });
    const configured = f.receivedBySocket[attachment][0] as {
      session: { tools: typeof CONVERSATION_TOOLS };
    };
    const jester = configured.session.tools.find(
      (tool) => tool.name === "execute_jester",
    );
    expect(jester?.parameters).toMatchObject({
      type: "object",
      required: ["intent"],
      additionalProperties: false,
    });
    expect(jester?.parameters).not.toHaveProperty("anyOf");
    await vi.waitFor(() =>
      expect(provider.getStatus().state).toBe("connected"),
    );
  };
  const events = (attachment: number, type: string) =>
    f.receivedBySocket[attachment]?.filter(
      (event) => (event as { type: string }).type === type,
    ) ?? [];
  const opening = session.replace(provider);
  await accepts(0);
  await opening;
  expect(session.press({ channel: null }, "initial")).toBe(true);
  session.appendAudio(Buffer.alloc(4800, 1));
  expect(session.release()).toBe(true);
  await vi.waitFor(() => expect(events(0, "response.create")).toHaveLength(1));
  f.send({ type: "input_audio_buffer.committed", item_id: "pilot-item" });
  f.send({
    type: "conversation.item.input_audio_transcription.completed",
    item_id: "pilot-item",
    transcript: "fixture",
  });
  f.send({ type: "response.created", response: { id: "r1" } });
  f.send({
    type: "response.output_audio.delta",
    response_id: "r1",
    item_id: "item",
    content_index: 0,
    delta: Buffer.alloc(960, 7).toString("base64"),
  });
  await vi.waitFor(() =>
    expect(delivered).toHaveBeenCalledWith("1", Buffer.alloc(960, 7)),
  );
  expect(transcript).toHaveBeenCalledWith("fixture", "pilot", true);
  const expires = evidence === "missing" || evidence === "mismatched";
  if (expires) {
    vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
    cleanup.push(async () => {
      vi.useRealTimers();
    });
  }
  expect(session.press({ channel: null }, "interruption")).toBe(true);
  session.appendAudio(Buffer.alloc(4800, 2));
  const replaceAfterAck = evidence.endsWith("replacement-after-ack");
  if (evidence !== "abandoned" && !replaceAfterAck)
    expect(session.release()).toBe(false);
  expect(events(0, "input_audio_buffer.commit")).toHaveLength(1);
  await vi.waitFor(() => expect(events(0, "response.cancel")).toHaveLength(1));
  expect(events(0, "conversation.item.truncate")).toHaveLength(0);
  f.send({
    type: "response.done",
    response: {
      id: "r1",
      status: "cancelled",
      output: [
        terminalAudioItem(evidence === "stale-item" ? "other-item" : "item"),
      ],
    },
  });
  session.onOwnedAudioEvent({
    type: "terminal",
    connectionId: "runtime-1",
    token: "1",
    outcome: "aborted",
    reason: "interrupted",
    ...(evidence === "unknown" ? {} : { playedSamples: 240 }),
  });
  if (evidence !== "unknown" && evidence !== "stale-item") {
    const truncate = {
      type: "conversation.item.truncate",
      item_id: "item",
      content_index: 0,
      audio_end_ms: 10,
    };
    await vi.waitFor(() =>
      expect(events(0, truncate.type)).toEqual([truncate]),
    );
    if (evidence === "replacement-before-ack")
      f.send({
        type: "response.output_item.added",
        response_id: "r1",
        item: { id: "replacement", type: "message", role: "assistant" },
      });
    else if (evidence !== "missing")
      f.send({
        ...truncate,
        type: "conversation.item.truncated",
        audio_end_ms: evidence === "mismatched" ? 0 : 10,
      });
  }
  if (evidence === "abandoned") {
    await vi.waitFor(() =>
      expect(provider.integrationRetirement.isCurrent("1")).toBe(true),
    );
    session.cancelInput();
    expect(provider.integrationRetirement.isCurrent("1")).toBe(false);
    expect(session.release()).toBe(false);
  }
  if (replaceAfterAck) {
    await vi.waitFor(() =>
      expect(provider.integrationRetirement.isCurrent("1")).toBe(true),
    );
    const type =
      evidence === "conversation-replacement-after-ack"
        ? "conversation.item.added"
        : "response.output_item.added";
    f.send({
      type,
      response_id: "r1",
      item: { id: "item", type: "message", role: "assistant" },
    });
    f.send({
      type,
      response_id: "r1",
      item: { id: "replacement", type: "message", role: "assistant" },
    });
    await vi.waitFor(() =>
      expect(provider.integrationRetirement.isCurrent("1")).toBe(false),
    );
    expect(session.release()).toBe(false);
  }
  if (evidence === "matched") {
    await vi.waitFor(() =>
      expect(events(0, "input_audio_buffer.commit")).toHaveLength(2),
    );
    expect(events(0, "response.create")).toHaveLength(2);
    expect(provider.integrationRetirement.isCurrent("1")).toBe(false);
    expect(f.sockets).toHaveLength(1);
    f.send({
      type: "response.output_audio.delta",
      response_id: "r1",
      item_id: "item",
      content_index: 0,
      delta: Buffer.alloc(960, 9).toString("base64"),
    });
    f.send({ type: "response.created", response: { id: "r2" } });
    f.send({
      type: "response.output_audio.delta",
      response_id: "r2",
      item_id: "next-item",
      content_index: 0,
      delta: Buffer.alloc(960, 8).toString("base64"),
    });
    await vi.waitFor(() =>
      expect(delivered).toHaveBeenLastCalledWith("2", Buffer.alloc(960, 8)),
    );
    expect(delivered).toHaveBeenCalledTimes(2);
    return;
  }
  if (expires) {
    if (evidence === "mismatched") {
      // A pong confirms the earlier invalid acknowledgement reached the client.
      const pong = once(f.sockets[0], "pong");
      f.sockets[0].ping();
      await pong;
    }
    expect(events(0, "input_audio_buffer.commit")).toHaveLength(1);
    expect(f.sockets).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(RETIREMENT_ACK_MS);
  }
  await accepts(1);
  expect(f.sockets[0].readyState).toBe(WebSocket.CLOSED);
  expect(events(0, "input_audio_buffer.append")).toHaveLength(1);
  expect(events(0, "input_audio_buffer.commit")).toHaveLength(1);
  expect(events(1, "input_audio_buffer.append")).toHaveLength(0);
  expect(events(1, "input_audio_buffer.commit")).toHaveLength(0);
  if (evidence === "unknown" || evidence === "stale-item")
    expect(events(0, "conversation.item.truncate")).toHaveLength(0);
  expect(session.press({ channel: null }, "fresh")).toBe(true);
  session.appendAudio(Buffer.alloc(4800, 3));
  expect(session.release()).toBe(true);
  await vi.waitFor(() => expect(events(1, "response.create")).toHaveLength(1));
  expect(events(1, "input_audio_buffer.commit")).toHaveLength(1);
  expect(events(1, "input_audio_buffer.append")).toEqual([
    {
      type: "input_audio_buffer.append",
      audio: Buffer.alloc(4800, 3).toString("base64"),
    },
  ]);
});

it.each([
  "audio first",
  "terminal first",
])("reports idle only after Integration output and generation settle (%s)", async (order) => {
  const credential = vi
    .spyOn(credentials, "readAccessToken")
    .mockResolvedValue("fake-access");
  cleanup.push(async () => {
    credential.mockRestore();
  });
  const f = await fixture();
  const provider = new OpenAIIntegrationProvider(f.path, f.transport);
  const done = vi.fn(() => provider.getIsResponding());
  const audioDone = vi.fn();
  const generationDone = vi.fn();
  provider.pcm.onAudioDone(audioDone);
  provider.pcm.onGenerationDone(generationDone);
  const session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    { done },
  );
  cleanup.push(() => session.close());
  session.enableIntegrationRetirement();
  session.setIntegrationConnection("runtime-1");
  const opening = session.replace(provider);
  await vi.waitFor(() =>
    expect(f.received[0]).toMatchObject({ type: "session.update" }),
  );
  f.send({
    type: "session.updated",
    session: (f.received[0] as { session: object }).session,
  });
  await opening;
  expect(session.press({ channel: null }, "input")).toBe(true);
  session.appendAudio(Buffer.alloc(4800, 1));
  expect(session.release()).toBe(true);
  f.send({ type: "response.created", response: { id: "r1" } });
  f.send({
    type: "response.output_audio.delta",
    response_id: "r1",
    item_id: "item",
    content_index: 0,
    delta: Buffer.alloc(960, 7).toString("base64"),
  });
  const audio = {
    type: "response.output_audio.done",
    response_id: "r1",
    item_id: "item",
    content_index: 0,
  };
  const terminal = {
    type: "response.done",
    response: { id: "r1", status: "completed", output: [terminalAudioItem()] },
  };
  if (order === "audio first") {
    f.send(audio);
    await vi.waitFor(() => expect(audioDone).toHaveBeenCalledWith("1"));
    expect(done).not.toHaveBeenCalled();
    expect(generationDone).not.toHaveBeenCalled();
    f.send(terminal);
  } else {
    f.send(terminal);
    f.send(audio);
  }
  await vi.waitFor(() => expect(done).toHaveBeenCalledOnce());
  expect(done).toHaveReturnedWith(false);
  expect(audioDone).toHaveBeenCalledOnce();
  expect(generationDone).toHaveBeenCalledExactlyOnceWith("1", "completed");
});

async function startedToolTurn(
  f: Awaited<ReturnType<typeof fixture>>,
  sendToolRequest: ToolDispatcher["sendToolRequest"],
  observer: ConversationObserver = {},
  beforeCreated?: () => void,
) {
  const session = new ConversationSession({ sendToolRequest }, observer);
  cleanup.push(async () => {
    await session.close();
  });
  const pending = session.startNative(f.provider, true);
  await vi.waitFor(() =>
    expect(f.received[0]).toMatchObject({ type: "session.update" }),
  );
  f.send({
    type: "session.updated",
    session: (f.received[0] as { session: object }).session,
  });
  const op = await pending;
  if (!op) throw new Error("fixture Start failed");
  expect(session.nativePress(op, 1)).toBe(true);
  expect(session.nativeInput(op, 1, 0, Buffer.alloc(960))).toBe(true);
  expect(session.nativeRelease(op, 1, 480)).toBe(true);
  await vi.waitFor(() =>
    expect(
      f.received.filter(
        (e) => (e as { type: string }).type === "response.create",
      ),
    ).toHaveLength(1),
  );
  beforeCreated?.();
  f.send({ type: "response.created", response: { id: "r1" } });
  if (beforeCreated) {
    for (let tick = 0; tick < 40 && !f.provider.getIsResponding(); tick++)
      await new Promise<void>((resolve) => setImmediate(resolve));
    expect(f.provider.getIsResponding()).toBe(true);
  } else
    await vi.waitFor(() => expect(f.provider.getIsResponding()).toBe(true));
  return { session, op };
}

function terminalAudioItem(itemId = "item") {
  return {
    id: itemId,
    type: "message",
    role: "assistant",
    status: "completed",
    content: [{ type: "output_audio", transcript: "" }],
  };
}

function terminalToolItem(callId: string) {
  return {
    id: `call-${callId}`,
    type: "function_call",
    status: "completed",
    call_id: callId,
    name: "execute_comm",
    arguments: JSON.stringify({ intent: "COMMS.TANKER_REQUEST_REFUEL" }),
  };
}

function completedToolItem(callId: string) {
  return {
    type: "response.output_item.done",
    response_id: "r1",
    item: {
      type: "function_call",
      status: "completed",
      call_id: callId,
      name: "execute_comm",
      arguments: JSON.stringify({ intent: "COMMS.TANKER_REQUEST_REFUEL" }),
    },
  };
}

onDarwin(
  "keeps initial and earned continuation authority through actual Core sends",
  async () => {
    const f = await fixture();
    const coordinator = new RioCoordinator("ws://127.0.0.1:1", {
      token: "fake",
    });
    const sent: object[] = [];
    Reflect.set(coordinator, "authenticated", true);
    Reflect.set(coordinator, "coreSocket", {
      readyState: WebSocket.OPEN,
      bufferedAmount: 0,
      send(raw: string) {
        const message = JSON.parse(raw);
        sent.push(message);
        queueMicrotask(() => {
          const pending = Reflect.get(coordinator, "pendingRequests") as Map<
            string,
            {
              resolve: (response: object) => void;
              timeout: ReturnType<typeof setTimeout>;
            }
          >;
          const entry = pending.get(message.payload.trace_id);
          if (!entry) return;
          clearTimeout(entry.timeout);
          pending.delete(message.payload.trace_id);
          entry.resolve({
            version: CONTRACT_VERSION,
            executed: true,
            trace_id: message.payload.trace_id,
          });
        });
      },
    });
    const session = new ConversationSession(coordinator);
    cleanup.push(async () => session.close());
    const starting = session.startNative(f.provider, true);
    await vi.waitFor(() =>
      expect(f.received[0]).toMatchObject({ type: "session.update" }),
    );
    f.send({
      type: "session.updated",
      session: (f.received[0] as { session: object }).session,
    });
    const op = await starting;
    if (!op) throw new Error("fixture Start failed");
    expect(session.nativePress(op, 1)).toBe(true);
    expect(session.nativeInput(op, 1, 0, Buffer.alloc(960))).toBe(true);
    expect(session.nativeRelease(op, 1, 480)).toBe(true);
    await vi.waitFor(() =>
      expect(f.received).toContainEqual({ type: "response.create" }),
    );
    expect(session.nativePress(op, 2)).toBe(false);
    f.send({ type: "response.created", response: { id: "r1" } });
    await vi.waitFor(() => expect(f.provider.getIsResponding()).toBe(true));
    f.send(completedToolItem("c1"));
    await vi.waitFor(() => expect(sent).toHaveLength(1));
    f.send({
      type: "response.done",
      response: {
        id: "r1",
        status: "completed",
        output: [terminalToolItem("c1")],
      },
    });
    await vi.waitFor(() =>
      expect(
        f.received.filter(
          (event) => (event as { type: string }).type === "response.create",
        ),
      ).toHaveLength(2),
    );
    expect(session.nativePress(op, 2)).toBe(false);
    f.send({ type: "response.created", response: { id: "r2" } });
    await vi.waitFor(() => expect(f.provider.getIsResponding()).toBe(true));
    f.send({ ...completedToolItem("c2"), response_id: "r2" });
    await vi.waitFor(() => expect(sent).toHaveLength(2));
    expect(sent).toEqual([
      expect.objectContaining({
        type: "tool_request",
        payload: expect.objectContaining({
          intent: "COMMS.TANKER_REQUEST_REFUEL",
        }),
      }),
      expect.objectContaining({
        type: "tool_request",
        payload: expect.objectContaining({
          intent: "COMMS.TANKER_REQUEST_REFUEL",
        }),
      }),
    ]);
  },
);

onDarwin(
  "rejects tool events before a response identity is admitted",
  async () => {
    const f = await fixture();
    const dispatch = vi.fn(async () => ({
      version: CONTRACT_VERSION,
      executed: true,
      trace_id: "admitted",
    }));
    const session = new ConversationSession({ sendToolRequest: dispatch });
    cleanup.push(async () => session.close());
    const pending = session.startNative(f.provider, true);
    await vi.waitFor(() =>
      expect(f.received[0]).toMatchObject({ type: "session.update" }),
    );
    f.send({
      type: "session.updated",
      session: (f.received[0] as { session: object }).session,
    });
    const op = await pending;
    if (!op) throw new Error("fixture Start failed");
    expect(session.nativePress(op, 1)).toBe(true);
    expect(session.nativeInput(op, 1, 0, Buffer.alloc(960))).toBe(true);
    expect(session.nativeRelease(op, 1, 480)).toBe(true);
    await vi.waitFor(() =>
      expect(
        f.received.filter(
          (e) => (e as { type: string }).type === "response.create",
        ),
      ).toHaveLength(1),
    );
    const valid = completedToolItem("c1");
    for (const responseId of [null, undefined, "", 7, "stale"]) {
      const invalid: Record<string, unknown> = {
        ...valid,
        response_id: responseId,
      };
      if (responseId === undefined) delete invalid.response_id;
      f.send(invalid);
    }
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(dispatch).not.toHaveBeenCalled();
    expect(session.nativeOperationId()).toBe(op);
    expect(f.provider.getStatus().state).toBe("connected");
    f.send({ type: "response.created", response: { id: "r1" } });
    await vi.waitFor(() => expect(f.provider.getIsResponding()).toBe(true));
    f.send(valid);
    await vi.waitFor(() => expect(dispatch).toHaveBeenCalledTimes(1));
  },
);

onDarwin(
  "waits for the proposing generation before one fast tool continuation",
  async () => {
    const f = await fixture();
    const dispatch = vi.fn(async () => ({
      version: CONTRACT_VERSION,
      executed: true,
      trace_id: "fast",
    }));
    const { session, op } = await startedToolTurn(f, dispatch);
    f.send(completedToolItem("c1"));
    await vi.waitFor(() => expect(dispatch).toHaveBeenCalledTimes(1));
    await new Promise((resolve) => setTimeout(resolve, 40));
    expect(
      f.received.filter(
        (e) => (e as { type: string }).type === "response.create",
      ),
    ).toHaveLength(1);
    f.send({
      type: "response.done",
      response: {
        id: "r1",
        status: "completed",
        output: [terminalToolItem("c1")],
      },
    });
    await vi.waitFor(() =>
      expect(
        f.received.filter(
          (e) => (e as { type: string }).type === "response.create",
        ),
      ).toHaveLength(2),
    );
    f.send({ type: "response.created", response: { id: "r2" } });
    await vi.waitFor(() => expect(f.provider.getIsResponding()).toBe(true));
    expect(session.nativeOperationId()).toBe(op);
    f.provider.notifyNativeResponseRetired(op, "r1");
    expect(
      f.received.filter(
        (e) => (e as { type: string }).type === "response.create",
      ),
    ).toHaveLength(2);
    expect(f.provider.getStatus().state).toBe("connected");
  },
);

onDarwin("sends two tool outputs before one continuation", async () => {
  const f = await fixture();
  let trace = 0;
  const dispatch = vi.fn(async () => ({
    version: CONTRACT_VERSION,
    executed: true,
    trace_id: `core-${++trace}`,
  }));
  const { session, op } = await startedToolTurn(f, dispatch);
  f.send(completedToolItem("c1"));
  f.send(completedToolItem("c2"));
  await vi.waitFor(() => expect(dispatch).toHaveBeenCalledTimes(2));
  f.send({
    type: "response.done",
    response: {
      id: "r1",
      status: "completed",
      output: [terminalToolItem("c1"), terminalToolItem("c2")],
    },
  });
  await vi.waitFor(() =>
    expect(
      f.received.filter(
        (e) =>
          (e as { type: string }).type === "function_call_output" ||
          ((e as { type: string }).type === "conversation.item.create" &&
            (e as { item?: { type?: string } }).item?.type ===
              "function_call_output"),
      ),
    ).toHaveLength(2),
  );
  await vi.waitFor(() =>
    expect(
      f.received.filter(
        (e) => (e as { type: string }).type === "response.create",
      ),
    ).toHaveLength(2),
  );
  f.send({ type: "response.created", response: { id: "r2" } });
  await vi.waitFor(() => expect(f.provider.getIsResponding()).toBe(true));
  expect(session.nativeOperationId()).toBe(op);
  expect(f.provider.getStatus().state).toBe("connected");
});

onDarwin(
  "waits for every tool result before one coalesced continuation",
  async () => {
    const f = await fixture();
    let settle!: (value: {
      version: typeof CONTRACT_VERSION;
      executed: boolean;
      trace_id: string;
    }) => void;
    let calls = 0;
    const dispatch = vi.fn((_intent, _args, hooks) => {
      calls++;
      hooks?.onSent(`multi-${calls}`);
      if (calls === 1)
        return new Promise<Parameters<typeof settle>[0]>((resolve) => {
          settle = resolve;
        });
      return Promise.resolve({
        version: CONTRACT_VERSION,
        executed: true,
        trace_id: "multi-2",
      });
    }) as ToolDispatcher["sendToolRequest"];
    const { session, op } = await startedToolTurn(f, dispatch);
    f.send(completedToolItem("c1"));
    f.send(completedToolItem("c2"));
    await vi.waitFor(() => expect(dispatch).toHaveBeenCalledTimes(2));
    f.send({
      type: "response.done",
      response: {
        id: "r1",
        status: "completed",
        output: [terminalToolItem("c1"), terminalToolItem("c2")],
      },
    });
    await new Promise((resolve) => setTimeout(resolve, 40));
    expect(
      f.received.filter(
        (e) => (e as { type: string }).type === "response.create",
      ),
    ).toHaveLength(1);
    settle({ version: CONTRACT_VERSION, executed: true, trace_id: "multi-1" });
    await vi.waitFor(() =>
      expect(
        f.received.filter(
          (e) => (e as { type: string }).type === "response.create",
        ),
      ).toHaveLength(2),
    );
    const continuation = f.received.findIndex(
      (e, index) =>
        index >
          f.received.findIndex(
            (first) => (first as { type: string }).type === "response.create",
          ) && (e as { type: string }).type === "response.create",
    );
    const outputs = f.received
      .slice(0, continuation)
      .filter(
        (e) =>
          (e as { item?: { type?: string } }).item?.type ===
          "function_call_output",
      )
      .map((e) => (e as { item: { call_id: string } }).item.call_id);
    expect(outputs.sort()).toEqual(["c1", "c2"]);
    f.send({ type: "response.created", response: { id: "r2" } });
    await vi.waitFor(() => expect(f.provider.getIsResponding()).toBe(true));
    expect(session.nativeOperationId()).toBe(op);
  },
);

onDarwin(
  "waits through audio drain and client playback before tool continuation",
  async () => {
    const f = await fixture();
    const dispatch = vi.fn(async () => ({
      version: CONTRACT_VERSION,
      executed: true,
      trace_id: "audio-tool",
    }));
    let output: { id: number; samples: number } | null = null;
    const { session, op } = await startedToolTurn(f, dispatch, {
      nativeAudio: () => true,
      nativeOutputDone: (_op, id, samples) => {
        output = { id, samples };
      },
    });
    f.send(completedToolItem("c1"));
    f.send({
      type: "response.output_audio.delta",
      response_id: "r1",
      item_id: "item",
      content_index: 0,
      delta: Buffer.alloc(960).toString("base64"),
    });
    f.send({
      type: "response.output_audio.done",
      response_id: "r1",
      item_id: "item",
      content_index: 0,
    });
    await vi.waitFor(() => expect(output).toEqual({ id: 1, samples: 480 }));
    await vi.waitFor(() => expect(dispatch).toHaveBeenCalledTimes(1));
    expect(
      f.received.filter(
        (e) => (e as { type: string }).type === "response.create",
      ),
    ).toHaveLength(1);
    f.send({
      type: "response.done",
      response: {
        id: "r1",
        status: "completed",
        output: [terminalToolItem("c1"), terminalAudioItem()],
      },
    });
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(
      f.received.filter(
        (e) => (e as { type: string }).type === "response.create",
      ),
    ).toHaveLength(1);
    const played = output as { id: number; samples: number } | null;
    if (!played) throw new Error("fixture output missing");
    expect(
      session.nativePlayback(op, played.id, played.samples, "complete"),
    ).toBe(true);
    await vi.waitFor(() =>
      expect(
        f.received.filter(
          (e) => (e as { type: string }).type === "response.create",
        ),
      ).toHaveLength(2),
    );
    f.send({ type: "response.created", response: { id: "r2" } });
    await vi.waitFor(() => expect(f.provider.getIsResponding()).toBe(true));
    expect(session.nativeOperationId()).toBe(op);
  },
);

onDarwin(
  "continues when the tool result arrives after generation completion",
  async () => {
    const f = await fixture();
    let settle!: (value: {
      version: typeof CONTRACT_VERSION;
      executed: boolean;
      trace_id: string;
    }) => void;
    const dispatch = vi.fn((_intent, _args, hooks) => {
      hooks?.onSent("late");
      return new Promise<Parameters<typeof settle>[0]>((resolve) => {
        settle = resolve;
      });
    }) as ToolDispatcher["sendToolRequest"];
    const { session, op } = await startedToolTurn(f, dispatch);
    f.send(completedToolItem("c1"));
    await vi.waitFor(() => expect(dispatch).toHaveBeenCalledTimes(1));
    f.send({
      type: "response.done",
      response: {
        id: "r1",
        status: "completed",
        output: [terminalToolItem("c1")],
      },
    });
    await new Promise((resolve) => setTimeout(resolve, 40));
    expect(
      f.received.filter(
        (e) => (e as { type: string }).type === "response.create",
      ),
    ).toHaveLength(1);
    settle({ version: CONTRACT_VERSION, executed: true, trace_id: "late" });
    await vi.waitFor(() =>
      expect(
        f.received.filter(
          (e) => (e as { type: string }).type === "response.create",
        ),
      ).toHaveLength(2),
    );
    f.send({ type: "response.created", response: { id: "r2" } });
    await vi.waitFor(() => expect(f.provider.getIsResponding()).toBe(true));
    expect(session.nativeOperationId()).toBe(op);
  },
);

onDarwin.each(["cancel", "End"])(
  "does not continue a tool result after %s",
  async (retirement) => {
    const f = await fixture();
    let settle!: (value: {
      version: typeof CONTRACT_VERSION;
      executed: boolean;
      trace_id: string;
    }) => void;
    const dispatch = vi.fn((_intent, _args, hooks) => {
      hooks?.onSent("stale");
      return new Promise<Parameters<typeof settle>[0]>((resolve) => {
        settle = resolve;
      });
    }) as ToolDispatcher["sendToolRequest"];
    const { session, op } = await startedToolTurn(f, dispatch);
    f.send(completedToolItem("c1"));
    await vi.waitFor(() => expect(dispatch).toHaveBeenCalledTimes(1));
    if (retirement === "End") {
      await session.endNative(op);
    } else {
      expect(session.nativeReady(op, false)).toBe(true);
      await vi.waitFor(() =>
        expect(f.received).toContainEqual({
          type: "response.cancel",
          event_id: expect.any(String),
          response_id: "r1",
        }),
      );
      f.send({
        type: "response.done",
        response: {
          id: "r1",
          status: "cancelled",
          output: [terminalToolItem("c1")],
        },
      });
    }
    f.provider.notifyNativeResponseRetired(op, "r1");
    settle({ version: CONTRACT_VERSION, executed: true, trace_id: "stale" });
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(
      f.received.filter(
        (e) => (e as { type: string }).type === "response.create",
      ),
    ).toHaveLength(1);
  },
);

onDarwin(
  "mints a fake client secret once, waits for matching configuration, and commits nonempty input once",
  async () => {
    const f = await fixture();
    const pending = f.provider.connect();
    expect(f.provider.connect()).toBe(pending);
    await vi.waitFor(() =>
      expect(f.received[0]).toMatchObject({ type: "session.update" }),
    );
    expect(f.requests).toHaveLength(1);
    expect(f.requests[0]?.headers).toMatchObject({
      authorization: "Bearer fake-access",
    });
    expect(JSON.parse(f.requests[0]!.body)).toEqual({
      session: { type: "realtime", model: "gpt-realtime-2.1" },
    });
    expect(f.upgrades[0]?.protocol).toBe(
      "realtime,openai-insecure-api-key.fake-ephemeral",
    );
    expect(f.provider.getStatus().state).not.toBe("connected");
    const update = f.received[0] as { session: object };
    f.send({
      type: "session.updated",
      session: { ...update.session, id: "server-generated" },
    });
    await pending;
    f.provider.native!.bindNativeOperation("op-one");
    f.provider.native!.appendNativeInput(Buffer.alloc(0));
    f.provider.native!.commitNativeInput();
    expect(f.received).toHaveLength(1);
    f.provider.native!.appendNativeInput(Buffer.alloc(960));
    f.provider.native!.commitNativeInput();
    f.provider.native!.commitNativeInput();
    await vi.waitFor(() =>
      expect(
        f.received.filter(
          (event) => (event as { type: string }).type === "response.create",
        ),
      ).toHaveLength(1),
    );
    await f.provider.disconnect();
  },
);

onDarwin(
  "routes a complete identified tool through the shared session and continues after tool-only done",
  async () => {
    const f = await fixture();
    const dispatch = vi.fn(async () => ({
      version: CONTRACT_VERSION,
      executed: true,
      trace_id: "core-trace",
    }));
    const session = new ConversationSession({ sendToolRequest: dispatch });
    cleanup.push(async () => {
      await session.close();
    });
    const pending = session.startNative(f.provider, true);
    await vi.waitFor(() =>
      expect(f.received[0]).toMatchObject({ type: "session.update" }),
    );
    f.send({
      type: "session.updated",
      session: (f.received[0] as { session: object }).session,
    });
    const op = await pending;
    expect(op).toBeTruthy();
    expect(await session.startNative(f.provider, true)).toBe(op);
    expect(f.requests).toHaveLength(1);
    await vi.waitFor(() =>
      expect(f.received).toContainEqual({
        type: "conversation.item.create",
        item: {
          type: "message",
          role: "system",
          content: [
            {
              type: "input_text",
              text: JSON.stringify({ channel: null, state: null }),
            },
          ],
        },
      }),
    );
    expect(session.nativePress(op!, 1)).toBe(true);
    expect(session.nativeInput(op!, 1, 0, Buffer.alloc(960))).toBe(true);
    expect(session.nativeRelease(op!, 1, 480)).toBe(true);
    await vi.waitFor(() =>
      expect(
        f.received.filter(
          (e) => (e as { type: string }).type === "response.create",
        ),
      ).toHaveLength(1),
    );
    f.send({ type: "response.created", response: { id: "r1" } });
    f.send({
      type: "response.output_item.done",
      response_id: "r1",
      item: {
        type: "function_call",
        status: "completed",
        call_id: "c1",
        name: "execute_comm",
        arguments: JSON.stringify({ intent: "COMMS.TANKER_REQUEST_REFUEL" }),
      },
    });
    f.send({
      type: "response.done",
      response: {
        id: "r1",
        status: "completed",
        output: [terminalToolItem("c1")],
      },
    });
    await vi.waitFor(() => expect(dispatch).toHaveBeenCalledTimes(1));
    await vi.waitFor(() =>
      expect(
        f.received.filter(
          (e) => (e as { type: string }).type === "response.create",
        ),
      ).toHaveLength(2),
    );
    expect(f.received).toContainEqual({
      type: "conversation.item.create",
      item: {
        type: "function_call_output",
        call_id: "c1",
        output: expect.stringContaining('"success":true'),
      },
    });
  },
);

onDarwin(
  "paces an identified audio burst before exact final and generation completion",
  async () => {
    const f = await fixture();
    const events: string[] = [];
    f.provider.native!.onNativeResponse(() => true);
    f.provider.native!.onNativeAudio((e) => {
      events.push(`audio:${e.startSample}:${e.pcm.length / 2}`);
      return true;
    });
    f.provider.native!.onNativeOutputDone((_op, _response, samples) => {
      events.push(`final:${samples}`);
      return true;
    });
    f.provider.native!.onNativeGenerationDone(() => {
      events.push("generation");
      return true;
    });
    const pending = f.provider.connect();
    await vi.waitFor(() =>
      expect(f.received[0]).toMatchObject({ type: "session.update" }),
    );
    f.send({
      type: "session.updated",
      session: (f.received[0] as { session: object }).session,
    });
    await pending;
    f.provider.native!.bindNativeOperation("op");
    f.send({ type: "response.created", response: { id: "r1" } });
    f.send({
      type: "response.output_audio.delta",
      response_id: "r1",
      item_id: "item",
      content_index: 0,
      delta: Buffer.alloc(960 * 3).toString("base64"),
    });
    f.send({
      type: "response.output_audio.done",
      response_id: "r1",
      item_id: "item",
      content_index: 0,
    });
    f.send({
      type: "response.done",
      response: {
        id: "r1",
        status: "completed",
        output: [terminalAudioItem()],
      },
    });
    await vi.waitFor(() => expect(events).toHaveLength(5));
    expect(events).toEqual([
      "generation",
      "audio:0:480",
      "audio:480:480",
      "audio:960:480",
      "final:1440",
    ]);
  },
);

onDarwin(
  "delivers a completed 31-second burst through the shared session",
  async () => {
    const f = await fixture();
    let session!: ConversationSession;
    let op!: string;
    const audio = vi.fn(
      (id: string, outputId: number, start: number, pcm: Buffer) =>
        session.nativePlayback(id, outputId, start + pcm.length / 2, "playing"),
    );
    const done = vi.fn();
    ({ session, op } = await startedToolTurn(
      f,
      vi.fn(),
      { nativeAudio: audio, nativeOutputDone: done },
      () =>
        vi.useFakeTimers({
          toFake: ["setTimeout", "clearTimeout", "performance"],
        }),
    ));
    try {
      for (let start = 0; start < 744_000; start += 12_000) {
        f.send({
          type: "response.output_audio.delta",
          response_id: "r1",
          item_id: "item",
          content_index: 0,
          delta: Buffer.alloc(24_000).toString("base64"),
        });
      }
      f.send({
        type: "response.output_audio.done",
        response_id: "r1",
        item_id: "item",
        content_index: 0,
      });
      f.send({
        type: "response.done",
        response: {
          id: "r1",
          status: "completed",
          output: [terminalAudioItem()],
        },
      });
      for (
        let tick = 0;
        tick < 100 &&
        !Reflect.get(f.provider, "active")?.retirement?.terminalCompleted;
        tick++
      )
        await new Promise<void>((resolve) => setImmediate(resolve));
      expect(
        Reflect.get(f.provider, "active")?.retirement?.terminalCompleted,
      ).toBe(true);
      expect(audio).not.toHaveBeenCalled();
      await vi.advanceTimersByTimeAsync(31_100);
      expect(audio).toHaveBeenCalledTimes(1_550);
      expect(done).toHaveBeenCalledExactlyOnceWith(op, 1, 744_000);
      expect(session.nativePlayback(op, 1, 744_000, "complete")).toBe(true);
      expect(session.nativeOperationId()).toBe(op);
      expect(f.provider.getStatus().state).toBe("connected");
    } finally {
      vi.useRealTimers();
    }
  },
);

onDarwin(
  "bounds a terminal response with missing audio final metadata",
  async () => {
    const f = await fixture();
    let session!: ConversationSession;
    const audio = vi.fn(
      (id: string, outputId: number, start: number, pcm: Buffer) =>
        session.nativePlayback(id, outputId, start + pcm.length / 2, "playing"),
    );
    const started = await startedToolTurn(
      f,
      vi.fn(),
      { nativeAudio: audio },
      () =>
        vi.useFakeTimers({
          toFake: ["setTimeout", "clearTimeout", "performance"],
        }),
    );
    session = started.session;
    try {
      f.send({
        type: "response.output_audio.delta",
        response_id: "r1",
        item_id: "item",
        content_index: 0,
        delta: Buffer.alloc(960).toString("base64"),
      });
      f.send({
        type: "response.done",
        response: {
          id: "r1",
          status: "completed",
          output: [terminalAudioItem()],
        },
      });
      for (
        let tick = 0;
        tick < 40 &&
        !Reflect.get(f.provider, "active")?.retirement?.terminalCompleted;
        tick++
      )
        await new Promise<void>((resolve) => setImmediate(resolve));
      expect(
        Reflect.get(f.provider, "active")?.retirement?.terminalCompleted,
      ).toBe(true);
      await vi.advanceTimersByTimeAsync(30_001);
      expect(audio).toHaveBeenCalledOnce();
      expect(session.nativeOperationId()).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  },
);

onDarwin.each([
  ["missing output items", undefined],
  ["audio absent from output items", []],
  ["mismatched audio item", [terminalAudioItem("other")]],
] as const)(
  "rejects terminal %s after an identified audio final",
  async (_reason, output) => {
    const f = await fixture();
    await startedToolTurn(f, vi.fn());
    f.send({
      type: "response.output_audio.delta",
      response_id: "r1",
      item_id: "item",
      content_index: 0,
      delta: Buffer.alloc(960).toString("base64"),
    });
    f.send({
      type: "response.output_audio.done",
      response_id: "r1",
      item_id: "item",
      content_index: 0,
    });
    f.send({
      type: "response.done",
      response: {
        id: "r1",
        status: "completed",
        ...(output === undefined ? {} : { output }),
      },
    });
    await vi.waitFor(() => expect(f.provider.getStatus().state).toBe("idle"));
  },
);

onDarwin("rejects a provider delta after audio final", async () => {
  const f = await fixture();
  await startedToolTurn(f, vi.fn());
  const delta = {
    type: "response.output_audio.delta",
    response_id: "r1",
    item_id: "item",
    content_index: 0,
    delta: Buffer.alloc(960).toString("base64"),
  };
  f.send(delta);
  f.send({
    type: "response.output_audio.done",
    response_id: "r1",
    item_id: "item",
    content_index: 0,
  });
  f.send(delta);
  await vi.waitFor(() => expect(f.provider.getStatus().state).toBe("idle"));
});

onDarwin(
  "keeps an early audio final until a later generation completion",
  async () => {
    const f = await fixture();
    const events: string[] = [];
    f.provider.native!.onNativeResponse(() => true);
    f.provider.native!.onNativeAudio(() => {
      events.push("audio");
      return true;
    });
    f.provider.native!.onNativeOutputDone(() => {
      events.push("final");
      return true;
    });
    f.provider.native!.onNativeGenerationDone(() => {
      events.push("generation");
      return true;
    });
    const pending = f.provider.connect();
    await vi.waitFor(() =>
      expect(f.received[0]).toMatchObject({ type: "session.update" }),
    );
    f.send({
      type: "session.updated",
      session: (f.received[0] as { session: object }).session,
    });
    await pending;
    f.provider.native!.bindNativeOperation("op");
    f.send({ type: "response.created", response: { id: "r1" } });
    f.send({
      type: "response.output_audio.delta",
      response_id: "r1",
      item_id: "item",
      content_index: 0,
      delta: Buffer.alloc(960).toString("base64"),
    });
    f.send({
      type: "response.output_audio.done",
      response_id: "r1",
      item_id: "item",
      content_index: 0,
    });
    await vi.waitFor(() => expect(events).toEqual(["audio", "final"]));
    f.send({
      type: "response.done",
      response: {
        id: "r1",
        status: "completed",
        output: [terminalAudioItem()],
      },
    });
    await vi.waitFor(() => expect(events).toContain("generation"));
    expect(events).toEqual(["audio", "final", "generation"]);
    expect(f.provider.getStatus().state).toBe("connected");
  },
);

onDarwin(
  "waits for audio final when the terminal response arrives first",
  async () => {
    const f = await fixture();
    const generation = vi.fn(() => true);
    const final = vi.fn(() => true);
    f.provider.native!.onNativeResponse(() => true);
    f.provider.native!.onNativeAudio(() => true);
    f.provider.native!.onNativeGenerationDone(generation);
    f.provider.native!.onNativeOutputDone(final);
    const connecting = f.provider.connect();
    await vi.waitFor(() =>
      expect(f.received[0]).toMatchObject({ type: "session.update" }),
    );
    f.send({
      type: "session.updated",
      session: (f.received[0] as { session: object }).session,
    });
    await connecting;
    f.provider.native!.bindNativeOperation("op");
    f.send({ type: "response.created", response: { id: "r1" } });
    f.send({
      type: "response.output_audio.delta",
      response_id: "r1",
      item_id: "item",
      content_index: 0,
      delta: Buffer.alloc(960).toString("base64"),
    });
    f.send({
      type: "response.done",
      response: {
        id: "r1",
        status: "completed",
        output: [terminalAudioItem()],
      },
    });
    await vi.waitFor(() =>
      expect(
        Reflect.get(f.provider, "active")?.retirement?.terminalCompleted,
      ).toBe(true),
    );
    expect(generation).not.toHaveBeenCalled();
    f.send({
      type: "response.output_audio.done",
      response_id: "r1",
      item_id: "item",
      content_index: 0,
    });
    await vi.waitFor(() =>
      expect(generation).toHaveBeenCalledExactlyOnceWith("op", "r1", {
        itemId: "item",
        contentIndex: 0,
        finalSamples: 480,
      }),
    );
    await vi.waitFor(() =>
      expect(final).toHaveBeenCalledExactlyOnceWith("op", "r1", 480),
    );
  },
);

onDarwin(
  "paces identical PCM independently of provider delta boundaries",
  async () => {
    const pcm = Buffer.alloc(1008 * 2);
    for (let sample = 0; sample < 1008; sample++)
      pcm.writeInt16LE((sample * 31) % 32768, sample * 2);
    async function deliver(chunkSamples: number) {
      const f = await fixture();
      const frames: Array<{
        operationId: string;
        responseId: string;
        itemId: string;
        contentIndex: number;
        startSample: number;
        pcm: Buffer;
        at: number;
      }> = [];
      const order: string[] = [];
      f.provider.native!.onNativeResponse(() => true);
      f.provider.native!.onNativeAudio((event) => {
        frames.push({ ...event, pcm: Buffer.from(event.pcm), at: Date.now() });
        order.push(`audio:${event.startSample}:${event.pcm.length / 2}`);
        return true;
      });
      f.provider.native!.onNativeOutputDone((_op, _response, samples) => {
        order.push(`final:${samples}`);
        return true;
      });
      f.provider.native!.onNativeGenerationDone(() => {
        order.push("generation");
        return true;
      });
      const pending = f.provider.connect();
      await vi.waitFor(() =>
        expect(f.received[0]).toMatchObject({ type: "session.update" }),
      );
      f.send({
        type: "session.updated",
        session: (f.received[0] as { session: object }).session,
      });
      await pending;
      f.provider.native!.bindNativeOperation("op");
      f.send({ type: "response.created", response: { id: "r1" } });
      for (let sample = 0; sample < 1008; sample += chunkSamples) {
        f.send({
          type: "response.output_audio.delta",
          response_id: "r1",
          item_id: "item",
          content_index: 0,
          delta: pcm
            .subarray(sample * 2, Math.min(sample + chunkSamples, 1008) * 2)
            .toString("base64"),
        });
      }
      f.send({
        type: "response.output_audio.done",
        response_id: "r1",
        item_id: "item",
        content_index: 0,
      });
      f.send({
        type: "response.done",
        response: {
          id: "r1",
          status: "completed",
          output: [terminalAudioItem()],
        },
      });
      await vi.waitFor(() => expect(order.at(-1)).toBe("final:1008"));
      return { frames, order };
    }
    const aligned = await deliver(480);
    const fragmented = await deliver(48);
    const expectedOrder = [
      "generation",
      "audio:0:480",
      "audio:480:480",
      "audio:960:48",
      "final:1008",
    ];
    expect(aligned.order).toEqual(expectedOrder);
    expect(fragmented.order).toEqual(expectedOrder);
    expect(fragmented.frames.map(({ at, ...frame }) => frame)).toEqual(
      aligned.frames.map(({ at, ...frame }) => frame),
    );
    expect(Buffer.concat(fragmented.frames.map((frame) => frame.pcm))).toEqual(
      pcm,
    );
    expect(
      fragmented.frames.at(-1)!.at - fragmented.frames[0]!.at,
    ).toBeLessThan(250);
  },
);

onDarwin.each(["incomplete", "in_progress", undefined])(
  "never dispatches an item with status %s",
  async (status) => {
    const f = await fixture();
    const dispatch = vi.fn(async () => ({
      version: CONTRACT_VERSION,
      executed: true,
      trace_id: "unexpected",
    }));
    const session = new ConversationSession({ sendToolRequest: dispatch });
    cleanup.push(async () => {
      await session.close();
    });
    const pending = session.startNative(f.provider, true);
    await vi.waitFor(() =>
      expect(f.received[0]).toMatchObject({ type: "session.update" }),
    );
    f.send({
      type: "session.updated",
      session: (f.received[0] as { session: object }).session,
    });
    const op = await pending;
    expect(op).toBeTruthy();
    expect(session.nativePress(op!, 1)).toBe(true);
    expect(session.nativeInput(op!, 1, 0, Buffer.alloc(960))).toBe(true);
    expect(session.nativeRelease(op!, 1, 480)).toBe(true);
    await vi.waitFor(() =>
      expect(f.received).toContainEqual({ type: "response.create" }),
    );
    f.send({ type: "response.created", response: { id: "r1" } });
    await vi.waitFor(() => expect(f.provider.getIsResponding()).toBe(true));
    f.send({
      type: "response.output_item.done",
      response_id: "r1",
      item: {
        type: "function_call",
        ...(status === undefined ? {} : { status }),
        call_id: "c1",
        name: "execute_comm",
        arguments: JSON.stringify({ intent: "COMMS.TANKER_REQUEST_REFUEL" }),
      },
    });
    f.send({
      type: "response.done",
      response: {
        id: "r1",
        status: "completed",
        output: [terminalToolItem("c1")],
      },
    });
    await vi.waitFor(() => expect(f.provider.getIsResponding()).toBe(false));
    expect(dispatch).not.toHaveBeenCalled();
  },
);

onDarwin(
  "reconciles completed client playback before provider terminal retirement releases input",
  async () => {
    const f = await fixture();
    const outputDone = vi.fn();
    const { session, op } = await startedToolTurn(f, vi.fn(), {
      nativeAudio: () => true,
      nativeOutputDone: outputDone,
    });
    f.send({
      type: "response.output_audio.delta",
      response_id: "r1",
      item_id: "item",
      content_index: 0,
      delta: Buffer.alloc(960).toString("base64"),
    });
    f.send({
      type: "response.output_audio.done",
      response_id: "r1",
      item_id: "item",
      content_index: 0,
    });
    await vi.waitFor(() => expect(outputDone).toHaveBeenCalledWith(op, 1, 480));
    // Only this exact client playback report earns the retained completed cursor.
    expect(session.nativePlayback(op, 1, 480, "complete")).toBe(true);
    const reconcile = vi.spyOn(f.provider, "reconcileNativeHistory");
    session.interrupt();
    expect(session.nativePress(op, 2)).toBe(false);
    await vi.waitFor(() =>
      expect(f.received).toContainEqual({
        type: "response.cancel",
        event_id: expect.any(String),
        response_id: "r1",
      }),
    );
    f.send({
      type: "response.done",
      response: {
        id: "r1",
        status: "completed",
        output: [terminalAudioItem()],
      },
    });
    await vi.waitFor(() =>
      expect(reconcile).toHaveBeenCalledWith("item", 0, 480),
    );
    expect(reconcile).toHaveBeenCalledTimes(1);
    await vi.waitFor(() =>
      expect(f.received).toContainEqual({
        type: "conversation.item.truncate",
        item_id: "item",
        content_index: 0,
        audio_end_ms: 20,
      }),
    );
    expect(session.nativePress(op, 2)).toBe(false);
    session.interrupt();
    expect(reconcile).toHaveBeenCalledTimes(1);
    f.send({
      type: "conversation.item.truncated",
      item_id: "item",
      content_index: 0,
      audio_end_ms: 20,
    });
    await vi.waitFor(() => expect(session.nativePress(op, 2)).toBe(true));
    expect(f.provider.getStatus().state).toBe("connected");
  },
);

onDarwin(
  "confirms completed playback history before End disconnect and admits a distinct Start",
  async () => {
    const f = await fixture();
    const outputDone = vi.fn();
    const dispatch = vi.fn();
    const { session, op } = await startedToolTurn(f, dispatch, {
      nativeAudio: () => true,
      nativeOutputDone: outputDone,
    });
    f.send({
      type: "response.output_audio.delta",
      response_id: "r1",
      item_id: "item",
      content_index: 0,
      delta: Buffer.alloc(960).toString("base64"),
    });
    f.send({
      type: "response.output_audio.done",
      response_id: "r1",
      item_id: "item",
      content_index: 0,
    });
    await vi.waitFor(() => expect(outputDone).toHaveBeenCalledWith(op, 1, 480));
    expect(session.nativePlayback(op, 1, 480, "complete")).toBe(true);
    const disconnect = vi.spyOn(f.provider, "disconnect");
    const ended = session.endNative(op);
    expect(session.nativeOperationId()).toBeNull();
    expect(session.nativePress(op, 2)).toBe(false);
    expect(await session.startNative(f.provider, true)).toBeNull();
    expect(disconnect).not.toHaveBeenCalled();
    await vi.waitFor(() =>
      expect(f.received).toContainEqual({
        type: "response.cancel",
        event_id: expect.any(String),
        response_id: "r1",
      }),
    );
    f.send({
      type: "response.done",
      response: {
        id: "r1",
        status: "completed",
        output: [terminalAudioItem()],
      },
    });
    await vi.waitFor(() =>
      expect(f.received).toContainEqual({
        type: "conversation.item.truncate",
        item_id: "item",
        content_index: 0,
        audio_end_ms: 20,
      }),
    );
    expect(disconnect).not.toHaveBeenCalled();
    f.send({
      type: "conversation.item.truncated",
      item_id: "item",
      content_index: 0,
      audio_end_ms: 20,
    });
    expect(await ended).toBe(true);
    expect(disconnect).toHaveBeenCalledTimes(1);
    expect(await f.provider.reconcileNativeHistory("item", 0, 480)).toBe(false);
    const count = f.received.length;
    const starting = session.startNative(f.provider, true);
    await vi.waitFor(() =>
      expect(f.received[count]).toMatchObject({ type: "session.update" }),
    );
    f.sockets[1].send(
      JSON.stringify({
        type: "session.updated",
        session: (f.received[count] as { session: object }).session,
      }),
    );
    const fresh = await starting;
    expect(fresh).toBeTruthy();
    expect(fresh).not.toBe(op);
    expect(f.sockets).toHaveLength(2);
    expect(session.nativePlayback(op, 1, 480, "complete")).toBe(false);
    expect(session.nativePress(op, 2)).toBe(false);
    expect(dispatch).not.toHaveBeenCalled();
    expect(await session.endNative(fresh)).toBe(true);
  },
);

onDarwin.each([
  "ambiguous audio",
  "zero-played audio",
  "absent media",
] as const)(
  "requires truthful End cancellation confirmation for %s after cleanup",
  async (history) => {
    const f = await fixture();
    const audio = vi.fn(() => true);
    const dispatch = vi.fn();
    const { session, op } = await startedToolTurn(f, dispatch, {
      nativeAudio: audio,
    });
    const cancel = vi.spyOn(f.provider, "cancelNativeResponse");
    const reconcile = vi.spyOn(f.provider, "reconcileNativeHistory");
    const disconnect = vi.spyOn(f.provider, "disconnect");
    const oldAttachment = Reflect.get(f.provider, "active");
    const ending = session.endNative(op);
    expect(session.nativeOperationId()).toBeNull();
    await vi.waitFor(() =>
      expect(f.received).toContainEqual({
        type: "response.cancel",
        event_id: expect.any(String),
        response_id: "r1",
      }),
    );
    f.send({
      type: "response.done",
      response: {
        id: "r1",
        status: "cancelled",
        output:
          history === "absent media"
            ? []
            : history === "ambiguous audio"
              ? [terminalAudioItem(), terminalAudioItem("second")]
              : [terminalAudioItem()],
      },
    });
    if (history === "zero-played audio") {
      await vi.waitFor(() =>
        expect(f.received).toContainEqual({
          type: "conversation.item.truncate",
          item_id: "item",
          content_index: 0,
          audio_end_ms: 0,
        }),
      );
      expect(disconnect).not.toHaveBeenCalled();
      expect(await session.startNative(f.provider, true)).toBeNull();
      f.send({
        type: "conversation.item.truncated",
        item_id: "item",
        content_index: 0,
        audio_end_ms: 0,
      });
    }
    expect(await ending).toBe(true);
    expect(disconnect).toHaveBeenCalledTimes(1);
    expect(oldAttachment.alive).toBe(false);
    expect(oldAttachment.socket.readyState).not.toBe(WebSocket.OPEN);
    expect(reconcile).not.toHaveBeenCalled();
    expect(audio).not.toHaveBeenCalled();
    expect(dispatch).not.toHaveBeenCalled();
    const count = f.received.length;
    const starting = session.startNative(f.provider, true);
    if (history === "ambiguous audio") {
      const admitted = vi.fn();
      void starting.then(admitted);
      await vi.waitFor(() => expect(admitted).toHaveBeenCalledWith(null));
      await expect(cancel.mock.results[0].value).rejects.toThrow(
        "OPENAI_SETUP_FAILED",
      );
      expect(f.requests).toHaveLength(1);
      expect(f.sockets).toHaveLength(1);
      expect(f.received).toHaveLength(count);
    } else {
      await expect(cancel.mock.results[0].value).resolves.toBeUndefined();
      await vi.waitFor(() =>
        expect(f.received[count]).toMatchObject({ type: "session.update" }),
      );
      f.sockets[1].send(
        JSON.stringify({
          type: "session.updated",
          session: (f.received[count] as { session: object }).session,
        }),
      );
      const fresh = await starting;
      expect(fresh).toBeTruthy();
      expect(fresh).not.toBe(op);
      expect(f.sockets).toHaveLength(2);
      expect(await session.endNative(fresh)).toBe(true);
    }
  },
);

onDarwin.each(["unavailable", "mismatched", "stale"] as const)(
  "rejects %s cancellation without touching the current attachment",
  async (target) => {
    const f = await fixture();
    cleanup.push(() => f.provider.disconnect());
    const health = vi.fn();
    f.provider.onHealth(health);
    let retiredSocket: WebSocket | null = null;
    let oldCancellation: Promise<boolean> | null = null;
    if (target !== "unavailable") {
      f.provider.onNativeResponse(() => true);
      const connecting = f.provider.connect();
      await vi.waitFor(() =>
        expect(f.received[0]).toMatchObject({ type: "session.update" }),
      );
      f.send({
        type: "session.updated",
        session: (f.received[0] as { session: object }).session,
      });
      await connecting;
      f.provider.bindNativeOperation("op");
      f.send({ type: "response.created", response: { id: "r1" } });
      await vi.waitFor(() => expect(f.provider.getIsResponding()).toBe(true));
      if (target === "stale") {
        retiredSocket = Reflect.get(f.provider, "active").socket;
        oldCancellation = f.provider.cancelNativeResponse("r1").then(
          () => true,
          () => false,
        );
        await vi.waitFor(() =>
          expect(f.received).toContainEqual({
            type: "response.cancel",
            event_id: expect.any(String),
            response_id: "r1",
          }),
        );
        // Allocate the replacement before the old rejection continuation runs.
        const disconnecting = f.provider.disconnect();
        const count = f.received.length;
        const connecting = f.provider.connect();
        await disconnecting;
        await vi.waitFor(() =>
          expect(f.received[count]).toMatchObject({ type: "session.update" }),
        );
        f.sockets[1].send(
          JSON.stringify({
            type: "session.updated",
            session: (f.received[count] as { session: object }).session,
          }),
        );
        await connecting;
        f.provider.bindNativeOperation("successor");
        f.sockets[1].send(
          JSON.stringify({ type: "response.created", response: { id: "r2" } }),
        );
        await vi.waitFor(() => expect(f.provider.getIsResponding()).toBe(true));
      }
    }
    const current = Reflect.get(f.provider, "active");
    const received = f.received.length;
    const healthCount = health.mock.calls.length;
    await expect(
      f.provider.cancelNativeResponse(target === "mismatched" ? "other" : "r1"),
    ).rejects.toThrow("OPENAI_SETUP_FAILED");
    if (oldCancellation) expect(await oldCancellation).toBe(false);
    retiredSocket?.emit(
      "message",
      Buffer.from(
        JSON.stringify({
          type: "response.done",
          response: {
            id: "r1",
            status: "cancelled",
            output: [terminalAudioItem()],
          },
        }),
      ),
    );
    await new Promise<void>((resolve) => setImmediate(resolve));
    expect(f.received).toHaveLength(received);
    expect(health).toHaveBeenCalledTimes(healthCount);
    expect(Reflect.get(f.provider, "active")).toBe(current);
    if (current) {
      expect(current.alive).toBe(true);
      expect(current.responseId).toBe(target === "stale" ? "r2" : "r1");
      expect(current.retirement.phase).toBe("generating");
      expect(f.provider.getStatus().state).toBe("connected");
    }
  },
);

onDarwin(
  "owns interrupt cancellation rejection while reporting provider loss",
  async () => {
    const f = await fixture();
    const health = vi.fn();
    const { session, op } = await startedToolTurn(f, vi.fn(), { health });
    const disconnect = vi.spyOn(f.provider, "disconnect");
    f.provider.interrupt();
    await vi.waitFor(() =>
      expect(f.received).toContainEqual({
        type: "response.cancel",
        event_id: expect.any(String),
        response_id: "r1",
      }),
    );
    f.send({
      type: "response.done",
      response: {
        id: "r1",
        status: "cancelled",
        output: [terminalAudioItem(), terminalAudioItem("second")],
      },
    });
    await vi.waitFor(() => expect(disconnect).toHaveBeenCalledTimes(1));
    await new Promise<void>((resolve) => setImmediate(resolve));
    expect(health).toHaveBeenCalledWith(false, "PROVIDER_LOST");
    expect(f.provider.getStatus().state).toBe("idle");
    expect(session.nativeOperationId()).toBeNull();
    expect(session.nativePress(op, 2)).toBe(false);
    expect(await session.startNative(f.provider, true)).toBeNull();
    // Vitest also observes any unhandled rejection from this void wrapper.
  },
);

onDarwin.each([
  "cancel",
  "zero truncate",
  "pending history",
  "measured truncate",
  "active partial",
] as const)(
  "closes End from the actual adapter %s stage before fresh attachment",
  async (stage) => {
    const f = await fixture();
    const audio = vi.fn(() => true);
    const done = vi.fn();
    const dispatch = vi.fn();
    const { session, op } = await startedToolTurn(f, dispatch, {
      nativeAudio: audio,
      nativeOutputDone: done,
    });
    if (stage !== "zero truncate") {
      f.send({
        type: "response.output_audio.delta",
        response_id: "r1",
        item_id: "item",
        content_index: 0,
        delta: Buffer.alloc(960).toString("base64"),
      });
      await vi.waitFor(() => expect(audio).toHaveBeenCalledTimes(1));
      if (stage === "active partial")
        expect(session.nativePlayback(op, 1, 240, "playing")).toBe(true);
      else {
        f.send({
          type: "response.output_audio.done",
          response_id: "r1",
          item_id: "item",
          content_index: 0,
        });
        await vi.waitFor(() => expect(done).toHaveBeenCalledWith(op, 1, 480));
        expect(session.nativePlayback(op, 1, 480, "complete")).toBe(true);
      }
    }
    let releaseHistory!: () => void;
    const actualReconcile = f.provider.reconcileNativeHistory.bind(f.provider);
    const reconcile = vi.spyOn(f.provider, "reconcileNativeHistory");
    if (stage === "pending history") {
      const handoff = new Promise<void>((resolve) => {
        releaseHistory = resolve;
      });
      reconcile.mockImplementation(async (...args) => {
        await handoff;
        return actualReconcile(...args);
      });
    }
    const disconnect = vi.spyOn(f.provider, "disconnect");
    session.interrupt();
    await vi.waitFor(() =>
      expect(f.received).toContainEqual({
        type: "response.cancel",
        event_id: expect.any(String),
        response_id: "r1",
      }),
    );
    let ending: Promise<boolean> | undefined;
    if (stage === "cancel" || stage === "active partial")
      ending = session.endNative(op);
    f.send({
      type: "response.done",
      response: {
        id: "r1",
        status: "cancelled",
        output: [terminalAudioItem()],
      },
    });
    if (stage === "pending history") {
      await vi.waitFor(() =>
        expect(reconcile).toHaveBeenCalledExactlyOnceWith("item", 0, 480),
      );
      ending = session.endNative(op);
      expect(disconnect).not.toHaveBeenCalled();
      releaseHistory();
    }
    const ms =
      stage === "zero truncate" ? 0 : stage === "active partial" ? 10 : 20;
    await vi.waitFor(() =>
      expect(f.received).toContainEqual({
        type: "conversation.item.truncate",
        item_id: "item",
        content_index: 0,
        audio_end_ms: ms,
      }),
    );
    if (!ending) ending = session.endNative(op);
    expect(session.nativeOperationId()).toBeNull();
    expect(session.nativePlayback(op, 1, 480, "complete")).toBe(false);
    expect(await session.startNative(f.provider, true)).toBeNull();
    expect(disconnect).not.toHaveBeenCalled();
    f.send(completedToolItem("stale"));
    f.send({
      type: "conversation.item.truncated",
      item_id: "item",
      content_index: 0,
      audio_end_ms: ms,
    });
    expect(await ending).toBe(true);
    expect(disconnect).toHaveBeenCalledTimes(1);
    if (stage === "zero truncate") expect(reconcile).not.toHaveBeenCalled();
    else
      expect(reconcile).toHaveBeenCalledExactlyOnceWith(
        "item",
        0,
        stage === "active partial" ? 240 : 480,
      );
    const count = f.received.length;
    const starting = session.startNative(f.provider, true);
    await vi.waitFor(() =>
      expect(f.received[count]).toMatchObject({ type: "session.update" }),
    );
    f.sockets[1].send(
      JSON.stringify({
        type: "session.updated",
        session: (f.received[count] as { session: object }).session,
      }),
    );
    const fresh = await starting;
    expect(fresh).toBeTruthy();
    if (!fresh) throw new Error("fixture fresh Start failed");
    expect(fresh).not.toBe(op);
    f.sockets[1].send(
      JSON.stringify({
        type: "conversation.item.truncated",
        item_id: "item",
        content_index: 0,
        audio_end_ms: ms,
      }),
    );
    expect(session.nativePress(op, 2)).toBe(false);
    expect(session.nativePress(fresh, 1)).toBe(true);
    expect(dispatch).not.toHaveBeenCalled();
    expect(audio).toHaveBeenCalledTimes(stage === "zero truncate" ? 0 : 1);
    session.nativeAbortInput(fresh, 1);
    await vi.waitFor(() =>
      expect(f.received).toContainEqual({ type: "input_audio_buffer.clear" }),
    );
    f.sockets[1].send(JSON.stringify({ type: "input_audio_buffer.cleared" }));
    expect(await session.endNative(fresh)).toBe(true);
  },
);

onDarwin.each(["wrong cursor", "missing acknowledgement"] as const)(
  "keeps failed actual closure history quarantined after cleanup: %s",
  async (failure) => {
    const f = await fixture();
    const done = vi.fn();
    const { session, op } = await startedToolTurn(f, vi.fn(), {
      nativeAudio: () => true,
      nativeOutputDone: done,
    });
    f.send({
      type: "response.output_audio.delta",
      response_id: "r1",
      item_id: "item",
      content_index: 0,
      delta: Buffer.alloc(960).toString("base64"),
    });
    f.send({
      type: "response.output_audio.done",
      response_id: "r1",
      item_id: "item",
      content_index: 0,
    });
    await vi.waitFor(() => expect(done).toHaveBeenCalledWith(op, 1, 480));
    expect(session.nativePlayback(op, 1, 480, "complete")).toBe(true);
    const disconnect = vi.spyOn(f.provider, "disconnect");
    const ending = session.endNative(op);
    await vi.waitFor(() =>
      expect(f.received).toContainEqual({
        type: "response.cancel",
        event_id: expect.any(String),
        response_id: "r1",
      }),
    );
    f.send({
      type: "response.done",
      response: {
        id: "r1",
        status: "completed",
        output: [terminalAudioItem()],
      },
    });
    await vi.waitFor(() =>
      expect(f.received).toContainEqual({
        type: "conversation.item.truncate",
        item_id: "item",
        content_index: 0,
        audio_end_ms: 20,
      }),
    );
    if (failure === "wrong cursor")
      f.send({
        type: "conversation.item.truncated",
        item_id: "item",
        content_index: 0,
        audio_end_ms: 10,
      });
    expect(await ending).toBe(true);
    expect(disconnect).toHaveBeenCalledTimes(1);
    expect(await session.startNative(f.provider, true)).toBeNull();
  },
);

onDarwin.each(["known", "unknown"] as const)(
  "handles %s playback after identified cancellation without replaying stale audio",
  async (evidence) => {
    const f = await fixture();
    const audio = vi.fn(() => true);
    f.provider.native!.onNativeResponse(() => true);
    f.provider.native!.onNativeAudio(audio);
    const pending = f.provider.connect();
    await vi.waitFor(() =>
      expect(f.received[0]).toMatchObject({ type: "session.update" }),
    );
    f.send({
      type: "session.updated",
      session: (f.received[0] as { session: object }).session,
    });
    await pending;
    f.provider.native!.bindNativeOperation("op");
    f.send({ type: "response.created", response: { id: "r1" } });
    f.send({
      type: "response.output_audio.delta",
      response_id: "r1",
      item_id: "item",
      content_index: 0,
      delta: Buffer.alloc(960).toString("base64"),
    });
    await vi.waitFor(() => expect(audio).toHaveBeenCalledTimes(1));
    const cancelling = f.provider.native!.cancelNativeResponse("r1");
    await vi.waitFor(() =>
      expect(f.received).toContainEqual({
        type: "response.cancel",
        event_id: expect.any(String),
        response_id: "r1",
      }),
    );
    f.send({
      type: "response.output_audio.delta",
      response_id: "r1",
      item_id: "item",
      content_index: 0,
      delta: Buffer.alloc(960).toString("base64"),
    });
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(audio).toHaveBeenCalledTimes(1);
    f.send({
      type: "response.done",
      response: {
        id: "r1",
        status: "cancelled",
        output: [terminalAudioItem()],
      },
    });
    await cancelling;
    const truncating = f.provider.native!.reconcileNativeHistory(
      "item",
      0,
      // The native boundary requires a number; exercise its runtime defense
      // against an absent checkpoint arriving from an untrusted caller.
      (evidence === "known"
        ? playbackCases.known.samples
        : playbackCases.unknown) as number,
    );
    if (evidence === "unknown") {
      expect(await truncating).toBe(false);
      expect(f.provider.getStatus().state).toBe("idle");
      expect(
        f.received.filter(
          (event) =>
            (event as { type: string }).type === "conversation.item.truncate",
        ),
      ).toHaveLength(0);
      return;
    }
    await vi.waitFor(() =>
      expect(f.received).toContainEqual({
        type: "conversation.item.truncate",
        item_id: "item",
        content_index: 0,
        audio_end_ms: playbackCases.known.endMs,
      }),
    );
    f.send({
      type: "conversation.item.truncated",
      item_id: "item",
      content_index: 0,
      audio_end_ms: playbackCases.known.endMs,
    });
    expect(await truncating).toBe(true);
    f.send({
      type: "response.output_audio.delta",
      response_id: "r1",
      item_id: "item",
      content_index: 0,
      delta: Buffer.alloc(960).toString("base64"),
    });
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(audio).toHaveBeenCalledTimes(1);
    expect(f.provider.getStatus().state).toBe("connected");
  },
);

onDarwin.each([
  "error before terminal",
  "terminal before error",
  "successor before error",
])("retires a naturally completed response with %s", async (ordering) => {
  const f = await fixture();
  const audio = vi.fn(() => true);
  const generation = vi.fn(() => false);
  const tool = vi.fn(async () => null);
  f.provider.native!.onNativeToolProposal(tool);
  f.provider.native!.onNativeResponse(() => true);
  f.provider.native!.onNativeAudio(audio);
  f.provider.native!.onNativeGenerationDone(generation);
  const connecting = f.provider.connect();
  await vi.waitFor(() =>
    expect(f.received[0]).toMatchObject({ type: "session.update" }),
  );
  f.send({
    type: "session.updated",
    session: (f.received[0] as { session: object }).session,
  });
  await connecting;
  f.provider.native!.bindNativeOperation("op");
  f.send({ type: "response.created", response: { id: "r1" } });
  f.send({
    type: "response.output_audio.delta",
    response_id: "r1",
    item_id: "item",
    content_index: 0,
    delta: Buffer.alloc(960).toString("base64"),
  });
  await vi.waitFor(() => expect(audio).toHaveBeenCalledTimes(1));
  const cancellation = Promise.resolve(
    f.provider.native!.cancelNativeResponse("r1"),
  ).then(
    () => true,
    () => false,
  );
  await vi.waitFor(() =>
    expect(f.received).toContainEqual({
      type: "response.cancel",
      event_id: expect.any(String),
      response_id: "r1",
    }),
  );
  const cancel = f.received.find(
    (event) => (event as { type: string }).type === "response.cancel",
  ) as { event_id: string };
  const expectedError = {
    type: "error",
    event_id: "server-error",
    error: {
      type: "invalid_request_error",
      code: "response_cancel_not_active",
      message:
        ordering === "terminal before error"
          ? "different provider prose"
          : "Cancellation failed: no active response found",
      param: null,
      event_id: cancel.event_id,
    },
  };
  if (ordering === "error before terminal") {
    f.send(expectedError);
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(f.provider.getStatus().state).toBe("connected");
    expect(f.provider.getIsResponding()).toBe(true);
  }
  // Generation won the race with cancellation, after the session retired it.
  f.send({
    type: "response.output_audio.done",
    response_id: "r1",
    item_id: "item",
    content_index: 0,
  });
  f.send({
    type: "response.done",
    response: {
      id: "r1",
      status: "completed",
      output: [terminalAudioItem()],
    },
  });
  expect(await cancellation).toBe(true);
  if (ordering === "terminal before error") f.send(expectedError);
  expect(generation).not.toHaveBeenCalled();
  const reconciled = f.provider.native!.reconcileNativeHistory("item", 0, 240);
  await vi.waitFor(() =>
    expect(f.received).toContainEqual({
      type: "conversation.item.truncate",
      item_id: "item",
      content_index: 0,
      audio_end_ms: 10,
    }),
  );
  f.send({
    type: "conversation.item.truncated",
    item_id: "item",
    content_index: 0,
    audio_end_ms: 10,
  });
  expect(await reconciled).toBe(true);
  if (ordering === "successor before error") {
    f.send({ type: "response.created", response: { id: "r2" } });
    f.send(expectedError);
  }
  f.send({
    type: "response.output_audio.delta",
    response_id: "r1",
    item_id: "item",
    content_index: 0,
    delta: Buffer.alloc(960).toString("base64"),
  });
  f.send({
    type: "response.output_audio.done",
    response_id: "r1",
    item_id: "item",
    content_index: 0,
  });
  f.send({
    type: "response.done",
    response: { id: "r1", status: "completed", output: [terminalAudioItem()] },
  });
  f.send(completedToolItem("retired-call"));
  await new Promise((resolve) => setTimeout(resolve, 50));
  expect(generation).not.toHaveBeenCalled();
  expect(tool).not.toHaveBeenCalled();
  expect(audio).toHaveBeenCalledTimes(1);
  expect(f.provider.getStatus().state).toBe("connected");
});

async function pendingCancelFixture(delivered = false) {
  const f = await fixture();
  f.provider.native!.onNativeResponse(() => true);
  const connecting = f.provider.connect();
  await vi.waitFor(() =>
    expect(f.received[0]).toMatchObject({ type: "session.update" }),
  );
  f.send({
    type: "session.updated",
    session: (f.received[0] as { session: object }).session,
  });
  await connecting;
  f.provider.native!.bindNativeOperation("op");
  f.send({ type: "response.created", response: { id: "r1" } });
  await vi.waitFor(() => expect(f.provider.getIsResponding()).toBe(true));
  if (delivered) {
    const audio = vi.fn(() => true);
    f.provider.native!.onNativeAudio(audio);
    f.send({
      type: "response.output_audio.delta",
      response_id: "r1",
      item_id: "item",
      content_index: 0,
      delta: Buffer.alloc(960).toString("base64"),
    });
    await vi.waitFor(() => expect(audio).toHaveBeenCalledTimes(1));
  }
  const cancellation = Promise.resolve(
    f.provider.native!.cancelNativeResponse("r1"),
  ).then(
    () => true,
    () => false,
  );
  await vi.waitFor(() =>
    expect(
      f.received.some(
        (e) => (e as { type: string }).type === "response.cancel",
      ),
    ).toBe(true),
  );
  const cancel = f.received.find(
    (e) => (e as { type: string }).type === "response.cancel",
  ) as { event_id: string };
  return { ...f, cancellation, cancelId: cancel.event_id };
}
onDarwin.each(["matching", "different item", "different content"])(
  "validates %s audio identity while zero truncation is pending",
  async (identity) => {
    const f = await pendingCancelFixture();
    const audio = vi.fn(() => true);
    f.provider.native!.onNativeAudio(audio);
    f.send({
      type: "response.done",
      response: {
        id: "r1",
        status: "completed",
        output: [terminalAudioItem()],
      },
    });
    await vi.waitFor(() =>
      expect(f.received).toContainEqual({
        type: "conversation.item.truncate",
        item_id: "item",
        content_index: 0,
        audio_end_ms: 0,
      }),
    );
    f.send({
      type: "response.output_audio.delta",
      response_id: "r1",
      item_id: identity === "different item" ? "other" : "item",
      content_index: identity === "different content" ? 1 : 0,
      delta: Buffer.alloc(960).toString("base64"),
    });
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(f.provider.getStatus().state).toBe(
      identity === "matching" ? "connected" : "idle",
    );
    if (identity === "matching") {
      f.send({
        type: "conversation.item.truncated",
        item_id: "item",
        content_index: 0,
        audio_end_ms: 0,
      });
      expect(await f.cancellation).toBe(true);
      expect(f.provider.getStatus().state).toBe("connected");
    } else expect(await f.cancellation).toBe(false);
    expect(audio).not.toHaveBeenCalled();
  },
);

onDarwin.each(["repeated", "conflicting"])(
  "rejects a %s terminal while zero truncation is pending",
  async (kind) => {
    const f = await pendingCancelFixture();
    f.send({
      type: "response.done",
      response: {
        id: "r1",
        status: "completed",
        output: [terminalAudioItem()],
      },
    });
    await vi.waitFor(() =>
      expect(f.received).toContainEqual({
        type: "conversation.item.truncate",
        item_id: "item",
        content_index: 0,
        audio_end_ms: 0,
      }),
    );
    f.send({
      type: "response.done",
      response: {
        id: "r1",
        status: "completed",
        output: [terminalAudioItem(kind === "conflicting" ? "other" : "item")],
      },
    });
    f.send({
      type: "conversation.item.truncated",
      item_id: "item",
      content_index: 0,
      audio_end_ms: 0,
    });
    expect(await f.cancellation).toBe(false);
    expect(f.provider.getStatus().state).toBe("idle");
  },
);

onDarwin.each([
  ["pending history", "repeated"],
  ["pending history", "conflicting"],
  ["measured truncation", "repeated"],
  ["measured truncation", "conflicting"],
])(
  "rejects a %s %s terminal without releasing its history",
  async (phase, kind) => {
    const f = await pendingCancelFixture(true);
    f.send({
      type: "response.done",
      response: {
        id: "r1",
        status: "completed",
        output: [terminalAudioItem()],
      },
    });
    expect(await f.cancellation).toBe(true);
    let reconcile: Promise<boolean> | undefined;
    if (phase === "measured truncation") {
      reconcile = Promise.resolve(
        f.provider.native!.reconcileNativeHistory("item", 0, 240),
      );
      await vi.waitFor(() =>
        expect(f.received).toContainEqual({
          type: "conversation.item.truncate",
          item_id: "item",
          content_index: 0,
          audio_end_ms: 10,
        }),
      );
    }
    f.send({
      type: "response.done",
      response: {
        id: "r1",
        status: "completed",
        output: [terminalAudioItem(kind === "conflicting" ? "other" : "item")],
      },
    });
    f.send({
      type: "conversation.item.truncated",
      item_id: "item",
      content_index: 0,
      audio_end_ms: 10,
    });
    await vi.waitFor(() => expect(f.provider.getStatus().state).toBe("idle"));
    if (reconcile) expect(await reconcile).toBe(false);
  },
);

onDarwin(
  "bounds a missing measured-history handoff without restoring delivery",
  async () => {
    const f = await pendingCancelFixture(true);
    f.send({
      type: "response.done",
      response: {
        id: "r1",
        status: "completed",
        output: [terminalAudioItem()],
      },
    });
    expect(await f.cancellation).toBe(true);
    expect(f.provider.getStatus().state).toBe("connected");
    await vi.waitFor(() => expect(f.provider.getStatus().state).toBe("idle"), {
      timeout: 1500,
    });
  },
);

onDarwin.each(["content index", "end time"])(
  "rejects a malformed truncation acknowledgement %s",
  async (dimension) => {
    const f = await pendingCancelFixture();
    f.send({
      type: "response.done",
      response: {
        id: "r1",
        status: "completed",
        output: [terminalAudioItem()],
      },
    });
    await vi.waitFor(() =>
      expect(f.received).toContainEqual({
        type: "conversation.item.truncate",
        item_id: "item",
        content_index: 0,
        audio_end_ms: 0,
      }),
    );
    f.send({
      type: "conversation.item.truncated",
      item_id: "item",
      content_index: dimension === "content index" ? "0" : 0,
      audio_end_ms: dimension === "end time" ? "0" : 0,
    });
    expect(await f.cancellation).toBe(false);
    expect(f.provider.getStatus().state).toBe("idle");
  },
);

function noActiveCancelError(eventId: string) {
  return {
    type: "error",
    event_id: "server-error",
    error: {
      type: "invalid_request_error",
      code: "response_cancel_not_active",
      message: "Cancellation failed: no active response found",
      param: null,
      event_id: eventId,
    },
  };
}

onDarwin.each([
  "wrong request",
  "unknown code",
  "null code",
  "wrong type",
  "missing outer id",
  "bad outer id",
  "missing details",
  "bad message",
  "bad param",
  "missing request",
])("closes a cancellation for %s error evidence", async (invalid) => {
  const f = await pendingCancelFixture();
  const event: Record<string, unknown> = noActiveCancelError(f.cancelId);
  const details = event.error as Record<string, unknown>;
  switch (invalid) {
    case "wrong request":
      details.event_id = "other-cancel";
      break;
    case "unknown code":
      details.code = "unrelated_error";
      break;
    case "null code":
      details.code = null;
      break;
    case "wrong type":
      details.type = "server_error";
      break;
    case "missing outer id":
      delete event.event_id;
      break;
    case "bad outer id":
      event.event_id = 1;
      break;
    case "missing details":
      delete event.error;
      break;
    case "bad message":
      details.message = 1;
      break;
    case "bad param":
      details.param = [];
      break;
    case "missing request":
      delete details.event_id;
      break;
  }
  f.send(event);
  expect(await f.cancellation).toBe(false);
  expect(f.provider.getStatus().state).toBe("idle");
});

onDarwin.each([
  "missing terminal",
  "wrong response",
  "ambiguous audio",
  "mismatched audio",
])("no-active cancellation error cannot retire %s history", async (invalid) => {
  const f = await pendingCancelFixture();
  f.send(noActiveCancelError(f.cancelId));
  if (invalid === "mismatched audio")
    f.send({
      type: "response.output_audio.delta",
      response_id: "r1",
      item_id: "observed",
      content_index: 0,
      delta: Buffer.alloc(960).toString("base64"),
    });
  if (invalid !== "missing terminal")
    f.send({
      type: "response.done",
      response: {
        id: invalid === "wrong response" ? "other-response" : "r1",
        status: "completed",
        output:
          invalid === "ambiguous audio"
            ? [terminalAudioItem(), terminalAudioItem("other")]
            : invalid === "mismatched audio"
              ? [terminalAudioItem()]
              : [],
      },
    });
  await f.cancellation;
  expect(f.provider.getStatus().state).toBe("idle");
  expect(
    f.received.some(
      (e) => (e as { type: string }).type === "conversation.item.truncate",
    ),
  ).toBe(false);
});

onDarwin.each(["duplicate", "expired", "cancelled terminal", "replacement"])(
  "closes unsupported %s cancellation error",
  async (invalid) => {
    const f = await pendingCancelFixture();
    f.send({
      type: "response.done",
      response: {
        id: "r1",
        status: invalid === "cancelled terminal" ? "cancelled" : "completed",
        output: [],
      },
    });
    expect(await f.cancellation).toBe(true);
    if (invalid === "replacement") {
      await f.provider.disconnect();
      const connecting = f.provider.connect();
      await vi.waitFor(() =>
        expect(
          f.received.filter(
            (e) => (e as { type: string }).type === "session.update",
          ),
        ).toHaveLength(2),
      );
      f.sockets[1].send(
        JSON.stringify({
          type: "session.updated",
          session: (f.received[0] as { session: object }).session,
        }),
      );
      await connecting;
      f.sockets[1].send(JSON.stringify(noActiveCancelError(f.cancelId)));
    } else {
      if (invalid === "expired")
        await new Promise((resolve) => setTimeout(resolve, 1010));
      f.send(noActiveCancelError(f.cancelId));
      if (invalid === "duplicate") {
        await new Promise((resolve) => setTimeout(resolve, 20));
        expect(f.provider.getStatus().state).toBe("connected");
        f.send(noActiveCancelError(f.cancelId));
      }
    }
    await vi.waitFor(() => expect(f.provider.getStatus().state).toBe("idle"));
  },
);

onDarwin(
  "rejects overlapping cancellation attempts without overwriting evidence",
  async () => {
    const f = await pendingCancelFixture();
    await expect(
      f.provider.native!.cancelNativeResponse("r1"),
    ).rejects.toThrow();
    expect(await f.cancellation).toBe(false);
    expect(f.provider.getStatus().state).toBe("idle");
    expect(
      f.received.filter(
        (e) => (e as { type: string }).type === "response.cancel",
      ),
    ).toHaveLength(1);
  },
);

onDarwin(
  "bounds retained cancellation requests without evicting live evidence",
  async () => {
    const f = await pendingCancelFixture();
    const now = vi.spyOn(Date, "now").mockReturnValue(Date.now());
    try {
      f.send({
        type: "response.done",
        response: { id: "r1", status: "completed", output: [] },
      });
      expect(await f.cancellation).toBe(true);
      for (let i = 2; i <= 65; i++) {
        const id = `r${i}`;
        f.send({ type: "response.created", response: { id } });
        await vi.waitFor(
          () => expect(f.provider.getIsResponding()).toBe(true),
          { interval: 1 },
        );
        const cancel = Promise.resolve(
          f.provider.native!.cancelNativeResponse(id),
        ).then(
          () => true,
          () => false,
        );
        if (i === 65) {
          expect(await cancel).toBe(false);
          break;
        }
        await vi.waitFor(
          () =>
            expect(
              f.received.filter(
                (e) => (e as { type: string }).type === "response.cancel",
              ),
            ).toHaveLength(i),
          { interval: 1 },
        );
        f.send({
          type: "response.done",
          response: { id, status: "completed", output: [] },
        });
        expect(await cancel).toBe(true);
      }
      expect(f.provider.getStatus().state).toBe("idle");
      expect(
        f.received.filter(
          (e) => (e as { type: string }).type === "response.cancel",
        ),
      ).toHaveLength(64);
      const ids = f.received
        .filter((e) => (e as { type: string }).type === "response.cancel")
        .map((e) => (e as { event_id: string }).event_id);
      expect(new Set(ids).size).toBe(64);
      expect(ids.every((id) => typeof id === "string" && id.length > 0)).toBe(
        true,
      );
    } finally {
      now.mockRestore();
    }
  },
);

onDarwin.each(["in-flight delta", "cancelled terminal only"])(
  "reconciles audio learned from %s to zero",
  async (source) => {
    const f = await fixture();
    let admitted!: () => void;
    const created = new Promise<void>((resolve) => {
      admitted = resolve;
    });
    f.provider.native!.onNativeResponse(() => {
      admitted();
      return true;
    });
    f.provider.native!.onNativeAudio(() => true);
    const connecting = f.provider.connect();
    await vi.waitFor(() =>
      expect(f.received[0]).toMatchObject({ type: "session.update" }),
    );
    f.send({
      type: "session.updated",
      session: (f.received[0] as { session: object }).session,
    });
    await connecting;
    f.provider.native!.bindNativeOperation("op");
    f.send({ type: "response.created", response: { id: "r1" } });
    await created;
    const cancelling = f.provider.native!.cancelNativeResponse("r1");
    await vi.waitFor(() =>
      expect(f.received).toContainEqual({
        type: "response.cancel",
        event_id: expect.any(String),
        response_id: "r1",
      }),
    );
    if (source === "in-flight delta")
      f.send({
        type: "response.output_audio.delta",
        response_id: "r1",
        item_id: "item",
        content_index: 0,
        delta: Buffer.alloc(960).toString("base64"),
      });
    f.send({
      type: "response.done",
      response: {
        id: "r1",
        status: "cancelled",
        output: [
          {
            id: "item",
            type: "message",
            role: "assistant",
            content: [{ type: "output_audio", transcript: "" }],
          },
        ],
      },
    });
    await vi.waitFor(() =>
      expect(f.received).toContainEqual({
        type: "conversation.item.truncate",
        item_id: "item",
        content_index: 0,
        audio_end_ms: 0,
      }),
    );
    f.send({
      type: "conversation.item.truncated",
      item_id: "item",
      content_index: 0,
      audio_end_ms: 0,
    });
    await cancelling;
    expect(f.provider.getStatus().state).toBe("connected");
  },
);

onDarwin(
  "closes an ambiguous cancelled terminal instead of reusing its history",
  async () => {
    const f = await fixture();
    let admitted!: () => void;
    const created = new Promise<void>((resolve) => {
      admitted = resolve;
    });
    f.provider.native!.onNativeResponse(() => {
      admitted();
      return true;
    });
    const connecting = f.provider.connect();
    await vi.waitFor(() =>
      expect(f.received[0]).toMatchObject({ type: "session.update" }),
    );
    f.send({
      type: "session.updated",
      session: (f.received[0] as { session: object }).session,
    });
    await connecting;
    f.provider.native!.bindNativeOperation("op");
    f.send({ type: "response.created", response: { id: "r1" } });
    await created;
    const cancelling = Promise.resolve(
      f.provider.native!.cancelNativeResponse("r1"),
    ).then(
      () => true,
      () => false,
    );
    await vi.waitFor(() =>
      expect(f.received).toContainEqual({
        type: "response.cancel",
        event_id: expect.any(String),
        response_id: "r1",
      }),
    );
    f.send({
      type: "response.done",
      response: {
        id: "r1",
        status: "cancelled",
        output: [terminalAudioItem("first"), terminalAudioItem("second")],
      },
    });
    expect(await cancelling).toBe(false);
    expect(f.provider.getStatus().state).toBe("idle");
    expect(
      f.received.filter(
        (e) => (e as { type: string }).type === "conversation.item.truncate",
      ),
    ).toHaveLength(0);
  },
);

onDarwin(
  "truncates completed zero-played audio and reuses the same session",
  async () => {
    const f = await fixture();
    const { session, op } = await startedToolTurn(f, vi.fn());
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
    try {
      f.send({
        type: "response.output_audio.delta",
        response_id: "r1",
        item_id: "item",
        content_index: 0,
        delta: Buffer.alloc(960).toString("base64"),
      });
      f.send({
        type: "response.output_audio.done",
        response_id: "r1",
        item_id: "item",
        content_index: 0,
      });
      f.send({
        type: "response.done",
        response: {
          id: "r1",
          status: "completed",
          output: [terminalAudioItem()],
        },
      });
      for (
        let tick = 0;
        tick < 40 &&
        !Reflect.get(f.provider, "active")?.retirement?.terminalCompleted;
        tick++
      )
        await new Promise<void>((resolve) => setImmediate(resolve));
      expect(Reflect.get(f.provider, "active")?.output?.delivered).toBe(0);
      expect(session.nativePress(op, 2)).toBe(false);
      for (
        let tick = 0;
        tick < 40 &&
        !f.received.some(
          (e) => (e as { type: string }).type === "conversation.item.truncate",
        );
        tick++
      )
        await new Promise<void>((resolve) => setImmediate(resolve));
      expect(f.received).toContainEqual({
        type: "conversation.item.truncate",
        item_id: "item",
        content_index: 0,
        audio_end_ms: 0,
      });
      f.send({
        type: "conversation.item.truncated",
        item_id: "item",
        content_index: 0,
        audio_end_ms: 0,
      });
      for (let tick = 0; tick < 40 && !session.nativePress(op, 3); tick++)
        await new Promise<void>((resolve) => setImmediate(resolve));
      expect(session.nativeOperationId()).toBe(op);
      expect(f.provider.getStatus().state).toBe("connected");
      expect(f.requests).toHaveLength(1);
    } finally {
      vi.useRealTimers();
    }
  },
);

onDarwin(
  "quarantines unreliable unheard history while fencing a healthy successor",
  async () => {
    const f = await fixture();
    let settle!: (value: {
      version: typeof CONTRACT_VERSION;
      executed: boolean;
      trace_id: string;
    }) => void;
    const dispatch = vi.fn((_intent, _args, hooks) => {
      hooks?.onSent("unheard");
      return new Promise<Parameters<typeof settle>[0]>((resolve) => {
        settle = resolve;
      });
    }) as ToolDispatcher["sendToolRequest"];
    const audio = vi.fn(() => true);
    const { session, op } = await startedToolTurn(f, dispatch, {
      nativeAudio: audio,
    });
    let retiredSocket: WebSocket | null = null;
    f.send(completedToolItem("c1"));
    await vi.waitFor(() => expect(dispatch).toHaveBeenCalledTimes(1));
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
    try {
      f.send({
        type: "response.output_audio.delta",
        response_id: "r1",
        item_id: "item",
        content_index: 0,
        delta: Buffer.alloc(960).toString("base64"),
      });
      const active = Reflect.get(f.provider, "active");
      for (let tick = 0; tick < 20 && active?.output?.samples !== 480; tick++)
        await new Promise<void>((resolve) => setImmediate(resolve));
      expect(active).toMatchObject({
        retirement: { terminalCompleted: null },
        output: { samples: 480, delivered: 0, queuedBytes: 960 },
      });
      retiredSocket = active.socket;
      expect(audio).not.toHaveBeenCalled();
      expect(session.nativePress(op, 2)).toBe(false);
      for (
        let tick = 0;
        tick < 20 &&
        !f.received.some(
          (e) => (e as { type: string }).type === "response.cancel",
        );
        tick++
      )
        await new Promise<void>((resolve) => setImmediate(resolve));
      f.send({
        type: "response.done",
        response: {
          id: "r1",
          status: "cancelled",
          output: [terminalToolItem("c1")],
        },
      });
      for (let tick = 0; tick < 20 && session.nativeOperationId(); tick++)
        await new Promise<void>((resolve) => setImmediate(resolve));
      expect(f.provider.getStatus().state).toBe("idle");
      expect(session.nativeOperationId()).toBeNull();
      expect(active.socket?.readyState).not.toBe(WebSocket.OPEN);
      expect(session.nativePress(op, 3)).toBe(false);
      await vi.advanceTimersByTimeAsync(200);
      expect(audio).not.toHaveBeenCalled();
      expect(
        f.received.filter(
          (e) => (e as { type: string }).type === "response.create",
        ),
      ).toHaveLength(1);
    } finally {
      vi.useRealTimers();
    }
    expect(await session.startNative(f.provider, true)).toBeNull();
    const successor = new ConversationSession(
      { sendToolRequest: dispatch },
      {
        nativeAudio: audio,
      },
    );
    cleanup.push(() => successor.close());
    await writeFile(
      f.path,
      JSON.stringify({ tokens: { access_token: "fake-fresh" } }),
    );
    const fresh = successor.startNative(f.provider, true);
    await vi.waitFor(() =>
      expect(
        f.received.filter(
          (e) => (e as { type: string }).type === "session.update",
        ),
      ).toHaveLength(2),
    );
    const update = f.received
      .filter((e) => (e as { type: string }).type === "session.update")
      .at(-1) as { session: object };
    f.sockets
      .at(-1)!
      .send(
        JSON.stringify({ type: "session.updated", session: update.session }),
      );
    const next = await fresh;
    expect(next).toBeTruthy();
    expect(next).not.toBe(op);
    expect(f.requests).toHaveLength(2);
    expect(f.upgrades).toHaveLength(2);
    expect(f.requests[1]?.headers).toMatchObject({
      authorization: "Bearer fake-fresh",
    });
    expect(Reflect.get(f.provider, "active").socket).not.toBe(retiredSocket);
    retiredSocket?.emit(
      "message",
      Buffer.from(
        JSON.stringify({ type: "response.created", response: { id: "late" } }),
      ),
    );
    f.provider.notifyNativeResponseRetired(op, "r1");
    settle({ version: CONTRACT_VERSION, executed: true, trace_id: "unheard" });
    await new Promise<void>((resolve) => setImmediate(resolve));
    expect(session.nativeOperationId()).toBeNull();
    expect(await session.startNative(f.provider, true)).toBeNull();
    expect(successor.nativeOperationId()).toBe(next);
    expect(f.provider.getStatus().state).toBe("connected");
    expect(audio).not.toHaveBeenCalled();
    expect(
      f.received.filter(
        (e) => (e as { type: string }).type === "response.create",
      ),
    ).toHaveLength(1);
  },
);

onDarwin(
  "rejects a near-expired minted secret before any upgrade",
  async () => {
    const f = await fixture({
      value: "fake-ephemeral",
      expires_at: Math.floor(Date.now() / 1000) + 2,
    });
    await expect(f.provider.connect()).rejects.toThrow("OPENAI_SETUP_FAILED");
    expect(f.upgrades).toHaveLength(0);
  },
);

onDarwin(
  "rejects redirects and millisecond expiry before opening a socket",
  async () => {
    const redirected = await fixture(undefined, 302);
    await expect(redirected.provider.connect()).rejects.toThrow(
      "OPENAI_SETUP_FAILED",
    );
    expect(redirected.upgrades).toHaveLength(0);
    const milliseconds = await fixture({
      value: "fake-ephemeral",
      expires_at: Date.now() + 60_000,
    });
    await expect(milliseconds.provider.connect()).rejects.toThrow(
      "OPENAI_SETUP_FAILED",
    );
    expect(milliseconds.upgrades).toHaveLength(0);
  },
);

onDarwin(
  "rejects unsafe sources before mint and oversized mint bodies before upgrade",
  async () => {
    const unsafe = await fixture();
    await chmod(unsafe.path, 0o644);
    await expect(unsafe.provider.connect()).rejects.toThrow(
      "OPENAI_SETUP_FAILED",
    );
    expect(unsafe.requests).toHaveLength(0);
    const eligible = {
      value: "fake-ephemeral",
      expires_at: Math.floor(Date.now() / 1000) + 60,
    };
    const paddingAtLimit = 65_536 - Buffer.byteLength(JSON.stringify(eligible));
    const legal = await fixture(eligible, 200, 0, paddingAtLimit);
    const pending = legal.provider.connect();
    await vi.waitFor(() =>
      expect(legal.received[0]).toMatchObject({ type: "session.update" }),
    );
    legal.send({
      type: "session.updated",
      session: (legal.received[0] as { session: object }).session,
    });
    await pending;
    expect(legal.upgrades).toHaveLength(1);
    const oversized = await fixture(eligible, 200, 0, paddingAtLimit + 1);
    await expect(oversized.provider.connect()).rejects.toThrow(
      "OPENAI_SETUP_FAILED",
    );
    expect(oversized.upgrades).toHaveLength(0);
  },
);

onDarwin("cancels pending mint and fences its late completion", async () => {
  const f = await fixture(undefined, 200, 150);
  const session = new ConversationSession({ sendToolRequest: vi.fn() });
  cleanup.push(async () => {
    await session.close();
  });
  const start = session.startNative(f.provider, true);
  await vi.waitFor(() => expect(f.requests).toHaveLength(1));
  expect(await session.endNative(null)).toBe(true);
  expect(await start).toBeNull();
  await new Promise((resolve) => setTimeout(resolve, 200));
  expect(f.upgrades).toHaveLength(0);
  expect(session.nativeOperationId()).toBeNull();
});

onDarwin(
  "admits a fresh explicit Start after the source is repaired",
  async () => {
    const f = await fixture();
    await chmod(f.path, 0o644);
    const session = new ConversationSession({ sendToolRequest: vi.fn() });
    cleanup.push(async () => {
      await session.close();
    });
    expect(await session.startNative(f.provider, true)).toBeNull();
    expect(f.requests).toHaveLength(0);
    await chmod(f.path, 0o600);
    await new Promise((resolve) => setTimeout(resolve, 50));
    const fresh = session.startNative(f.provider, true);
    await vi.waitFor(() =>
      expect(f.received[0]).toMatchObject({ type: "session.update" }),
    );
    f.send({
      type: "session.updated",
      session: (f.received[0] as { session: object }).session,
    });
    expect(await fresh).toBeTruthy();
    expect(f.requests).toHaveLength(1);
  },
);

onDarwin(
  "allows a fresh explicit setup after pending mint is cancelled",
  async () => {
    const f = await fixture(undefined, 200, 150);
    const first = f.provider.connect();
    void first.catch(() => {});
    await vi.waitFor(() => expect(f.requests).toHaveLength(1));
    await f.provider.disconnect();
    await expect(first).rejects.toThrow("OPENAI_SETUP_FAILED");
    const fresh = f.provider.connect();
    await vi.waitFor(() => expect(f.requests).toHaveLength(2));
    await vi.waitFor(() =>
      expect(f.received[0]).toMatchObject({ type: "session.update" }),
    );
    f.send({
      type: "session.updated",
      session: (f.received[0] as { session: object }).session,
    });
    await fresh;
    expect(f.provider.getStatus().state).toBe("connected");
  },
);

onDarwin(
  "rejects a mismatched effective configuration before binding or input",
  async () => {
    const f = await fixture();
    const pending = f.provider.connect();
    await vi.waitFor(() =>
      expect(f.received[0]).toMatchObject({ type: "session.update" }),
    );
    const update = f.received[0] as { session: { audio: { output: object } } };
    f.send({
      type: "session.updated",
      session: {
        ...update.session,
        audio: {
          ...update.session.audio,
          output: { ...update.session.audio.output, voice: "other" },
        },
      },
    });
    await expect(pending).rejects.toThrow("OPENAI_SETUP_FAILED");
    expect(() => f.provider.native!.bindNativeOperation("op")).toThrow(
      "OPENAI_SETUP_FAILED",
    );
  },
);

onDarwin(
  "closes when a clear acknowledgement is missing before input reuse",
  async () => {
    const f = await fixture();
    const pending = f.provider.connect();
    await vi.waitFor(() =>
      expect(f.received[0]).toMatchObject({ type: "session.update" }),
    );
    f.send({
      type: "session.updated",
      session: (f.received[0] as { session: object }).session,
    });
    await pending;
    f.provider.native!.bindNativeOperation("op");
    f.provider.native!.appendNativeInput(Buffer.alloc(960));
    const clear = f.provider.native!.discardNativeInput();
    expect(() =>
      f.provider.native!.appendNativeInput(Buffer.alloc(960)),
    ).toThrow("OPENAI_SETUP_FAILED");
    await expect(clear).rejects.toThrow("OPENAI_SETUP_FAILED");
    expect(f.provider.getStatus().state).toBe("idle");
  },
);

onDarwin(
  "rejects a complete malformed tool call without Core dispatch",
  async () => {
    const f = await fixture();
    const proposal = vi.fn(async () => ({
      output: "ok",
      continueResponse: true,
    }));
    f.provider.native!.onNativeResponse(() => true);
    f.provider.native!.onNativeToolProposal(proposal);
    const pending = f.provider.connect();
    await vi.waitFor(() =>
      expect(f.received[0]).toMatchObject({ type: "session.update" }),
    );
    f.send({
      type: "session.updated",
      session: (f.received[0] as { session: object }).session,
    });
    await pending;
    f.provider.native!.bindNativeOperation("op");
    f.send({ type: "response.created", response: { id: "r1" } });
    f.send({
      type: "response.output_item.done",
      response_id: "r1",
      item: {
        type: "function_call",
        status: "completed",
        call_id: "c1",
        name: "execute_comm",
        arguments: "{",
      },
    });
    await vi.waitFor(() => expect(f.provider.getStatus().state).toBe("idle"));
    expect(proposal).not.toHaveBeenCalled();
  },
);

it("selects OpenAI without reading the configured source", () => {
  vi.stubEnv("RIO_PROVIDER", "openai");
  vi.stubEnv("RIO_CODEX_AUTH_PATH", "/definitely/missing/private.json");
  vi.stubEnv("RIO_CLOUD_SOURCE", "kiki_frontend");
  expect(configuredProvider()).toBeInstanceOf(OpenAIProvider);
  vi.unstubAllEnvs();
});

onDarwin(
  "General configures the native OpenAI wire with neutral policy and no tools",
  async () => {
    const f = await fixture();
    const dispatch = vi.fn();
    const session = new ConversationSession(
      { sendToolRequest: dispatch },
      {},
      10_000,
      "general",
    );
    cleanup.push(() => session.close());
    const pending = session.startNative(f.provider, true);
    await vi.waitFor(() =>
      expect(f.received[0]).toMatchObject({ type: "session.update" }),
    );
    const update = f.received[0] as { session: object };
    expect(update.session).toMatchObject({
      instructions: GENERAL_CONVERSATION_INSTRUCTIONS,
      tools: [],
    });
    f.send({ type: "session.updated", session: update.session });
    const op = await pending;
    expect(op).toBeTruthy();
    expect(dispatch).not.toHaveBeenCalled();
    await session.endNative(op);
  },
);

describe("OpenAI transport with fixture credentials", () => {
  it("version-1 DCS context replaces instructions and accepts only matched updates without creating history items", async () => {
    const f = await fixture();
    cleanup.push(() => f.provider.disconnect());
    const connected = f.provider.connect();
    await vi.waitFor(() =>
      expect(f.received[0]).toMatchObject({ type: "session.update" }),
    );
    f.send({
      type: "session.updated",
      session: (f.received[0] as { session: object }).session,
    });
    await connected;
    f.provider.bindNativeOperation("op");
    const binding = {
      core_instance_id: "core",
      generation: 1,
      mission_id: "mission",
      player_revision: 1,
    };
    f.provider.updateContext({ channel: null, state: "old cockpit", binding });
    await vi.waitFor(() => expect(f.received).toHaveLength(2));
    expect(f.received[1]).toMatchObject({ type: "session.update" });
    f.send({
      type: "session.updated",
      session: (f.received[1] as { session: object }).session,
    });
    f.provider.updateContext({
      channel: null,
      state: "fresh cockpit",
      binding: { ...binding, player_revision: 2 },
    });
    await vi.waitFor(() => expect(f.received).toHaveLength(3));
    const update = f.received[2] as { session: { instructions: string } };
    expect(update.session.instructions).toContain("fresh cockpit");
    expect(update.session.instructions).not.toContain("old cockpit");
    expect(
      f.received.some(
        (item) =>
          (item as { type: string }).type === "conversation.item.create",
      ),
    ).toBe(false);
    f.send({ type: "session.updated", session: update.session });
    await new Promise((resolve) => setTimeout(resolve, 5));
    expect(f.provider.getStatus().state).toBe("connected");
  });

  beforeEach(() => {
    // Keep transport and cancellation coverage portable while the real reader
    // enforces Darwin ACL checks in the integration and credential tests.
    vi.spyOn(credentials, "readAccessToken").mockResolvedValue("fake-access");
  });
  afterEach(() => {
    vi.mocked(credentials.readAccessToken).mockRestore();
  });

  it.each([
    "minimal",
    "low",
  ] as const)("explicitly requests and verifies opt-in %s reasoning effort", async (reasoningEffort) => {
    const f = await fixture();
    cleanup.push(() => f.provider.disconnect());
    f.provider.configure({
      instructions: "test instructions",
      tools: CONVERSATION_TOOLS,
      profile: INITIAL_AIRBRIDGE_PROFILE,
      reasoningEffort,
    });
    const connecting = f.provider.connect();
    await vi.waitFor(() =>
      expect(f.received[0]).toMatchObject({
        type: "session.update",
        session: { reasoning: { effort: reasoningEffort } },
      }),
    );
    f.send({
      type: "session.updated",
      session: (f.received[0] as { session: object }).session,
    });
    await connecting;
    expect(f.provider.getStatus().state).toBe("connected");
  });
  it.each([
    undefined,
    { effort: "medium" },
    { effort: "minimal" },
    null,
  ])("rejects missing or mismatched requested reasoning acknowledgement %j", async (reasoning) => {
    const f = await fixture();
    cleanup.push(() => f.provider.disconnect());
    f.provider.configure({
      instructions: "test instructions",
      tools: CONVERSATION_TOOLS,
      profile: INITIAL_AIRBRIDGE_PROFILE,
      reasoningEffort: "low",
    });
    const connected = f.provider.connect().then(
      () => true,
      () => false,
    );
    await vi.waitFor(() =>
      expect(f.received[0]).toMatchObject({ type: "session.update" }),
    );
    f.send({
      type: "session.updated",
      session: { ...(f.received[0] as { session: object }).session, reasoning },
    });
    expect(await connected).toBe(false);
    expect(f.provider.getStatus().state).not.toBe("connected");
  });
  it("keeps reasoning unspecified by default and rejects unsupported explicit values", async () => {
    const f = await fixture();
    cleanup.push(() => f.provider.disconnect());
    expect(() =>
      f.provider.configure({
        instructions: "test",
        tools: [],
        profile: INITIAL_AIRBRIDGE_PROFILE,
        reasoningEffort: "high" as "low",
      }),
    ).toThrow("OPENAI_SETUP_FAILED");
    const connecting = f.provider.connect();
    await vi.waitFor(() =>
      expect(f.received[0]).toMatchObject({ type: "session.update" }),
    );
    expect((f.received[0] as { session: object }).session).not.toHaveProperty(
      "reasoning",
    );
    f.send({
      type: "session.updated",
      session: {
        ...(f.received[0] as { session: object }).session,
        reasoning: { effort: "medium" },
      },
    });
    await connecting;
    expect(f.provider.getStatus().state).toBe("connected");
  });

  it("fences replacement input and shared speech until clear acknowledgement", async () => {
    const f = await fixture();
    cleanup.push(() => f.provider.disconnect());
    const connected = f.provider.connect();
    await vi.waitFor(() => expect(f.received).toHaveLength(1));
    f.send({
      type: "session.updated",
      session: (f.received[0] as { session: object }).session,
    });
    await connected;
    f.provider.bindNativeOperation("op-clear");
    f.provider.appendNativeInput(Buffer.alloc(960, 3));
    const clearing = f.provider.discardNativeInput();
    const turn = { operationId: "op-clear", utteranceId: 2, authorityEpoch: 2 };
    expect(() => f.provider.appendNativeInput(Buffer.alloc(960, 7))).toThrow();
    expect(() => f.provider.commitNativeInput()).toThrow();
    expect(() => f.provider.commitNativeText(turn, "Review my call")).toThrow();
    await vi.waitFor(() => expect(f.received).toHaveLength(3));
    expect(f.received[1]).toMatchObject({
      type: "input_audio_buffer.append",
      audio: Buffer.alloc(960, 3).toString("base64"),
    });
    expect(f.received[2]).toEqual({ type: "input_audio_buffer.clear" });
    f.send({ type: "input_audio_buffer.cleared" });
    await clearing;
    f.provider.commitNativeText(turn, "Review my call");
    await vi.waitFor(() => expect(f.received).toHaveLength(5));
    expect(f.received[3]).toMatchObject({
      type: "conversation.item.create",
      item: { content: [{ type: "input_text", text: "Review my call" }] },
    });
    expect(f.received[4]).toMatchObject({ type: "response.create" });
    expect(
      f.received.some(
        (event) =>
          (event as { type: string }).type === "input_audio_buffer.commit",
      ),
    ).toBe(false);
  });

  it("uses released shared text for speech without staging or committing native audio", async () => {
    const f = await fixture();
    cleanup.push(() => f.provider.disconnect());
    f.provider.configure({
      profile: INITIAL_AIRBRIDGE_PROFILE,
      instructions: "Speak only authorized Instructor dialogue",
      tools: [],
      reasoningEffort: "minimal",
    });
    const connected = f.provider.connect();
    await vi.waitFor(() => expect(f.received).toHaveLength(1));
    f.send({
      type: "session.updated",
      session: (f.received[0] as { session: object }).session,
    });
    await connected;
    f.provider.bindNativeOperation("op-shared");
    f.provider.commitNativeText(
      { operationId: "op-shared", utteranceId: 1, authorityEpoch: 1 },
      "Why is heading required?",
    );
    await vi.waitFor(() => expect(f.received).toHaveLength(3));
    expect(f.received[1]).toMatchObject({
      type: "conversation.item.create",
      item: {
        role: "user",
        content: [{ type: "input_text", text: "Why is heading required?" }],
      },
    });
    expect(f.received[2]).toMatchObject({
      type: "response.create",
      response: { output_modalities: ["audio"], tool_choice: "none" },
    });
    expect(
      f.received.some((e) =>
        (e as { type: string }).type.startsWith("input_audio_buffer."),
      ),
    ).toBe(false);
    expect(() =>
      f.provider.commitNativeText(
        { operationId: "stale", utteranceId: 2, authorityEpoch: 2 },
        "bad",
      ),
    ).toThrow();
  });

  it("shares bounded provisional context with an unbound text-only Director without inference", async () => {
    const { RadioScenarioDirector } = await import("./scenario-director");
    const f = await fixture();
    const director = new RadioScenarioDirector(f.provider);
    cleanup.push(() => director.disconnect());
    const connected = director.connect();
    await vi.waitFor(() => expect(f.received).toHaveLength(1));
    f.send({
      type: "session.updated",
      session: (f.received[0] as { session: object }).session,
    });
    await connected;
    director.observe({
      phase: "capture",
      provisional: true,
      text: "Navy Fallon",
    });
    await vi.waitFor(() => expect(f.received).toHaveLength(2));
    expect(f.received[1]).toMatchObject({
      type: "conversation.item.create",
      item: { role: "system" },
    });
    expect(
      f.received.some(
        (e) => (e as { type: string }).type === "response.create",
      ),
    ).toBe(false);
    const pending = director.act(
      {
        phase: "released",
        finalTranscript: { text: "Navy Fallon Tower", unclear: false },
      },
      new AbortController().signal,
    );
    await vi.waitFor(() => expect(f.received).toHaveLength(3));
    expect(f.received[2]).toMatchObject({
      type: "response.create",
      response: {
        conversation: "none",
        input: [{ type: "message", role: "user" }],
        output_modalities: ["text"],
        tool_choice: { type: "function", name: "radio_scene" },
      },
    });
    f.send({ type: "response.created", response: { id: "scene-1" } });
    f.send({
      type: "response.done",
      response: {
        id: "scene-1",
        status: "completed",
        output: [
          {
            type: "function_call",
            name: "radio_scene",
            call_id: "scene-call",
            arguments: JSON.stringify({
              action: "clarify",
              speaker: "tower",
              context: "",
              dialogue: "Say again your complete call.",
              slow: false,
            }),
          },
        ],
      },
    });
    await expect(pending).resolves.toMatchObject({
      action: "clarify",
      speaker: "tower",
    });
  });

  it("Director required health reports unexpected loss and never reconnects from act", async () => {
    const { RadioScenarioDirector } = await import("./scenario-director");
    const f = await fixture();
    const director = new RadioScenarioDirector(f.provider);
    cleanup.push(() => director.disconnect());
    const health = vi.fn();
    director.onHealth(health);
    const connected = director.connect();
    await vi.waitFor(() => expect(f.received).toHaveLength(1));
    f.send({
      type: "session.updated",
      session: (f.received[0] as { session: object }).session,
    });
    await connected;
    expect(health).toHaveBeenLastCalledWith(true);
    await f.provider.disconnect();
    expect(health).toHaveBeenLastCalledWith(false);
    await expect(
      director.act({ phase: "released" }, new AbortController().signal),
    ).rejects.toThrow("DIRECTOR_UNAVAILABLE");
    expect(f.requests).toHaveLength(1);
  });
  it("intentional Director turn cancellation retires its text session without reporting required loss", async () => {
    const { RadioScenarioDirector } = await import("./scenario-director");
    const f = await fixture();
    const director = new RadioScenarioDirector(f.provider);
    cleanup.push(() => director.disconnect());
    const health = vi.fn();
    director.onHealth(health);
    const connected = director.connect();
    await vi.waitFor(() => expect(f.received).toHaveLength(1));
    f.send({
      type: "session.updated",
      session: (f.received[0] as { session: object }).session,
    });
    await connected;
    const controller = new AbortController();
    const request = director.act({ phase: "released" }, controller.signal);
    const rejected = expect(request).rejects.toThrow();
    await vi.waitFor(() => expect(f.received).toHaveLength(2));
    controller.abort();
    await rejected;
    expect(health.mock.calls).toEqual([[true]]);
    const reconnect = director.connect();
    await vi.waitFor(() => expect(f.received).toHaveLength(3));
    f.sockets[1].send(
      JSON.stringify({
        type: "session.updated",
        session: (f.received[2] as { session: object }).session,
      }),
    );
    await reconnect;
    expect(health.mock.calls).toEqual([[true], [true]]);
  });

  it("streams isolated Director arguments before completion without persisting speculative history", async () => {
    const { RadioScenarioDirector } = await import("./scenario-director");
    const f = await fixture();
    const director = new RadioScenarioDirector(f.provider);
    cleanup.push(() => director.disconnect());
    const connected = director.connect();
    await vi.waitFor(() => expect(f.received).toHaveLength(1));
    f.send({
      type: "session.updated",
      session: (f.received[0] as { session: object }).session,
    });
    await connected;
    const prefix = vi.fn();
    const pending = director.act(
      {
        phase: "speculative",
        provisionalTranscript: { text: "Navy Fallon Tower" },
      },
      new AbortController().signal,
      prefix,
    );
    await vi.waitFor(() => expect(f.received).toHaveLength(2));
    expect(f.received[1]).toMatchObject({
      type: "response.create",
      response: { conversation: "none", input: [{ role: "user" }] },
    });
    f.send({ type: "response.created", response: { id: "spec-1" } });
    const args = JSON.stringify({
      action: "clarify",
      speaker: "tower",
      slow: false,
      context: "",
      dialogue: "Say again. Full call please.",
    });
    const split = args.indexOf(" Full");
    for (const delta of [args.slice(0, split), args.slice(split)]) {
      f.send({
        type: "response.function_call_arguments.delta",
        response_id: "spec-1",
        item_id: "item-spec",
        delta,
      });
    }
    await vi.waitFor(() =>
      expect(prefix).toHaveBeenLastCalledWith(
        "Say again. Full call please.",
        false,
        "clarify",
      ),
    );
    expect(prefix.mock.calls[0]).toEqual(["Say again.", false, "clarify"]);
    f.send({
      type: "response.done",
      response: {
        id: "spec-1",
        status: "completed",
        output: [
          {
            id: "item-spec",
            type: "function_call",
            name: "radio_scene",
            call_id: "call-spec",
            arguments: args,
          },
        ],
      },
    });
    await expect(pending).resolves.toMatchObject({ action: "clarify" });
    expect(f.received).toHaveLength(2);
  });

  it.each([
    "foreign-response",
    "changed-final",
  ])("rejects %s streamed Director arguments", async (kind) => {
    const { RadioScenarioDirector } = await import("./scenario-director");
    const f = await fixture();
    const director = new RadioScenarioDirector(f.provider);
    cleanup.push(() => director.disconnect());
    const connected = director.connect();
    await vi.waitFor(() => expect(f.received).toHaveLength(1));
    f.send({
      type: "session.updated",
      session: (f.received[0] as { session: object }).session,
    });
    await connected;
    const pending = director.act(
      { phase: "speculative" },
      new AbortController().signal,
      () => {},
    );
    const rejected = expect(pending).rejects.toThrow();
    await vi.waitFor(() => expect(f.received).toHaveLength(2));
    f.send({ type: "response.created", response: { id: "spec-1" } });
    const args = JSON.stringify({
      action: "clarify",
      speaker: "tower",
      slow: false,
      context: "",
      dialogue: "Say again.",
    });
    f.send({
      type: "response.function_call_arguments.delta",
      response_id: kind === "foreign-response" ? "other" : "spec-1",
      item_id: "item-spec",
      delta: args,
    });
    if (kind === "changed-final")
      f.send({
        type: "response.done",
        response: {
          id: "spec-1",
          status: "completed",
          output: [
            {
              id: "item-spec",
              type: "function_call",
              name: "radio_scene",
              call_id: "call-spec",
              arguments: args.replace("Say again.", "Proceed."),
            },
          ],
        },
      });
    await rejected;
  });

  // Uses the actual Director requestText cancellation and WebSocket retirement.
  async function recoveringTrainingFixture() {
    const { DeterministicProvider } = await import("./deterministic");
    const { DirectorTrainingProvider } = await import("./training-directed");
    const { RadioScenarioDirector } = await import("./scenario-director");
    const f = await fixture();
    const base = new DeterministicProvider(true);
    let text = LESSON.initial;
    let partial: (text: string) => void = () => {};
    const director = new RadioScenarioDirector(f.provider);
    const provider = new DirectorTrainingProvider(
      base,
      director,
      {
        synthesize: async () => Buffer.alloc(960, 2),
      },
      {
        connect: async () => {},
        disconnect: async () => {},
        begin: (_turn, callback) => {
          partial = callback;
        },
        append: () => {},
        discard: async () => {},
        commit: async () => ({ text, unclear: false }),
      },
      {
        connect: async () => {},
        disconnect: async () => {},
        observe: () => {},
        assess: async () => ({ summary: "private", result: "conversation" }),
      },
    );
    const audio = vi.fn(
      (_op: string, _output: number, _start: number, _pcm: Buffer) => true,
    );
    const done = vi.fn();
    const session = new ConversationSession(
      { sendToolRequest: vi.fn() },
      {
        nativeAudio: audio,
        nativeOutputDone: done,
      },
      10000,
      "training",
    );
    cleanup.push(() => session.close());
    const started = session.startNative(provider, true);
    await vi.waitFor(() =>
      expect(f.received[0]).toMatchObject({ type: "session.update" }),
    );
    f.send({
      type: "session.updated",
      session: (f.received[0] as { session: object }).session,
    });
    const op = (await started)!;
    Reflect.get(provider, "scene").heard("brief", LESSON.brief);
    const press = (utterance: number) => {
      expect(session.nativePress(op, utterance)).toBe(true);
      expect(session.nativeInput(op, utterance, 0, Buffer.alloc(960, 1))).toBe(
        true,
      );
    };
    const ackReconnect = async () => {
      await vi.waitFor(() => expect(f.sockets).toHaveLength(2));
      await vi.waitFor(() =>
        expect(
          f.received.filter((e: any) => e.type === "session.update"),
        ).toHaveLength(2),
      );
      const update = f.received
        .filter((e: any) => e.type === "session.update")
        .at(-1) as { session: object };
      f.sockets[1].send(
        JSON.stringify({ type: "session.updated", session: update.session }),
      );
    };
    const requests = () =>
      f.received.filter((e: any) => e.type === "response.create");
    return {
      ...f,
      provider,
      session,
      op,
      audio,
      done,
      press,
      ackReconnect,
      requests,
      setText: (value: string) => {
        text = value;
      },
      partial: (value: string) => partial(value),
    };
  }
  it("early tower interruption recovers the real Director transport before same-session retry", async () => {
    const f = await recoveringTrainingFixture();
    f.press(1);
    expect(f.session.nativeRelease(f.op, 1, 480)).toBe(true);
    await vi.waitFor(() => expect(f.requests()).toHaveLength(1));
    f.send({ type: "response.created", response: { id: "early-clearance" } });
    f.send({
      type: "response.function_call_arguments.delta",
      response_id: "early-clearance",
      item_id: "early-item",
      delta:
        '{"action":"clearance","speaker":"tower","slow":false,"context":"","dialogue":"Gunfighter One One, ',
    });
    await vi.waitFor(() => expect(f.audio).toHaveBeenCalledTimes(1));
    expect(f.session.nativePress(f.op, 2, f.audio.mock.calls[0][1], 240)).toBe(
      false,
    );
    await vi.waitFor(() => expect(f.sockets).toHaveLength(2));
    expect(f.session.nativeOperationId()).toBe(f.op);
    expect(f.session.nativePress(f.op, 2)).toBe(false);
    await f.ackReconnect();
    await vi.waitFor(() => expect(f.session.nativePress(f.op, 2)).toBe(true));
    expect(f.session.nativeInput(f.op, 2, 0, Buffer.alloc(960, 1))).toBe(true);
    expect(f.session.nativeRelease(f.op, 2, 480)).toBe(true);
    await vi.waitFor(() => expect(f.requests()).toHaveLength(2));
    const response = {
      action: "clearance",
      speaker: "tower",
      slow: false,
      context: "",
      dialogue: LESSON.clearance,
    };
    f.sockets[1].send(
      JSON.stringify({ type: "response.created", response: { id: "retry" } }),
    );
    f.sockets[1].send(
      JSON.stringify({
        type: "response.done",
        response: {
          id: "retry",
          status: "completed",
          output: [
            {
              type: "function_call",
              name: "radio_scene",
              call_id: "retry-call",
              arguments: JSON.stringify(response),
            },
          ],
        },
      }),
    );
    await vi.waitFor(() => expect(f.done).toHaveBeenCalledTimes(1));
    expect(f.session.nativeOperationId()).toBe(f.op);
    expect(Reflect.get(f.provider, "scene").context()).toMatchObject({
      stage: "initial",
      pending: "clearance",
    });
  });
  it("stalled obsolete request is retired without its terminal response before final Director inference", async () => {
    const f = await recoveringTrainingFixture();
    f.press(1);
    f.partial(LESSON.initial);
    await vi.waitFor(() => expect(f.requests()).toHaveLength(1));
    f.setText("Navy Fallon Tower Hornet One One ready for departure");
    expect(f.session.nativeRelease(f.op, 1, 480)).toBe(true);
    await vi.waitFor(() => expect(f.sockets).toHaveLength(2));
    expect(f.requests()).toHaveLength(1);
    await f.ackReconnect();
    await vi.waitFor(() => expect(f.requests()).toHaveLength(2));
    expect(f.session.nativeOperationId()).toBe(f.op);
    const final = f.requests()[1] as any;
    expect(JSON.stringify(final.response.input)).toContain("Hornet");
  });
  it("End during real Director recovery cannot revive a retired operation", async () => {
    const f = await recoveringTrainingFixture();
    f.press(1);
    f.partial(LESSON.initial);
    await vi.waitFor(() => expect(f.requests()).toHaveLength(1));
    f.setText("Another final call requesting tower clearance");
    expect(f.session.nativeRelease(f.op, 1, 480)).toBe(true);
    await vi.waitFor(() => expect(f.sockets).toHaveLength(2));
    await f.session.endNative(f.op);
    expect(f.session.nativeOperationId()).toBeNull();
    expect(f.provider.getStatus().state).toBe("idle");
    expect(f.requests()).toHaveLength(1);
    expect(f.audio).not.toHaveBeenCalled();
  });
  it.each([
    false,
    true,
  ])("End during early tower%s skips or cancels recovery without latching retirement", async (alreadyRecovering) => {
    const f = await recoveringTrainingFixture();
    f.press(1);
    expect(f.session.nativeRelease(f.op, 1, 480)).toBe(true);
    await vi.waitFor(() => expect(f.requests()).toHaveLength(1));
    f.send({ type: "response.created", response: { id: "end-early" } });
    f.send({
      type: "response.function_call_arguments.delta",
      response_id: "end-early",
      item_id: "end-item",
      delta:
        '{"action":"clearance","speaker":"tower","slow":false,"context":"","dialogue":"Gunfighter One One, ',
    });
    await vi.waitFor(() => expect(f.audio).toHaveBeenCalledTimes(1));
    if (alreadyRecovering) {
      expect(
        f.session.nativePress(f.op, 2, f.audio.mock.calls[0][1], 240),
      ).toBe(false);
      await vi.waitFor(() => expect(f.sockets).toHaveLength(2));
      // Deliberately never acknowledge session.updated for recovery.
    }
    await f.session.endNative(f.op);
    await vi.waitFor(() =>
      expect(Reflect.get(f.session, "nativeRetiring")).toBe(false),
    );
    expect(f.session.nativeOperationId()).toBeNull();
    expect(f.sockets).toHaveLength(alreadyRecovering ? 2 : 1);
    expect(f.audio).toHaveBeenCalledTimes(1);
    const oldCount = f.sockets.length;
    const restarted = f.session.startNative(f.provider, true);
    await vi.waitFor(() => expect(f.sockets).toHaveLength(oldCount + 1));
    const updateCount = oldCount + 1;
    await vi.waitFor(() =>
      expect(
        f.received.filter((e: any) => e.type === "session.update"),
      ).toHaveLength(updateCount),
    );
    const update = f.received
      .filter((e: any) => e.type === "session.update")
      .at(-1) as { session: object };
    f.sockets
      .at(-1)!
      .send(
        JSON.stringify({ type: "session.updated", session: update.session }),
      );
    expect(await restarted).toBeTruthy();
  });

  it.each([
    "success",
    "cancelled",
    "logger-throws",
  ])("records private monotonic text timing for %s without changing settlement", async (kind) => {
    const f = await fixture();
    f.provider.configure({
      profile: INITIAL_AIRBRIDGE_PROFILE,
      textOnly: true,
      instructions: "PRIVATE-INSTRUCTIONS-é",
      tools: [],
    });
    cleanup.push(() => f.provider.disconnect());
    const connected = f.provider.connect();
    await vi.waitFor(() => expect(f.received).toHaveLength(1));
    f.send({
      type: "session.updated",
      session: (f.received[0] as { session: object }).session,
    });
    await connected;
    const controller = new AbortController();
    const input = JSON.stringify({
      phase: "released",
      turn: {
        operationId: "op-timing",
        utteranceId: 4,
        authorityEpoch: 2,
        ignored: "PRIVATE-TURN",
      },
      finalTranscript: { text: "PRIVATE-TRANSCRIPT-é" },
    });
    if (kind === "logger-throws")
      timingLog.mockImplementation(() => {
        throw new Error("LOGGER");
      });
    const onArguments = vi.fn();
    const pending = f.provider.requestText(
      input,
      controller.signal,
      "radio_scene",
      { isolated: true, onArguments },
    );
    const rejection =
      kind === "cancelled"
        ? expect(pending).rejects.toThrow("OPENAI_SETUP_FAILED")
        : undefined;
    await vi.waitFor(() => expect(f.received).toHaveLength(2));
    f.send({ type: "response.created", response: { id: "timing-response" } });
    f.send({
      type: "response.function_call_arguments.delta",
      response_id: "timing-response",
      item_id: "timing-item",
      delta: '{"private":"OUTPUT"}',
    });
    // Wait for the first validated streamed delta before cancelling or settling.
    await vi.waitFor(() => expect(onArguments).toHaveBeenCalledOnce());
    if (kind === "cancelled") {
      controller.abort();
      await rejection;
    } else {
      f.send({
        type: "response.done",
        response: {
          id: "timing-response",
          status: "completed",
          output: [
            {
              id: "timing-item",
              type: "function_call",
              name: "radio_scene",
              call_id: "timing-call",
              arguments: '{"private":"OUTPUT"}',
            },
          ],
        },
      });
      await expect(pending).resolves.toBe('{"private":"OUTPUT"}');
    }
    const calls = timingLog.mock.calls.filter(
      (call) => call[1] === "Text request timing",
    );
    expect(calls).toHaveLength(1);
    const metadata = calls[0][0];
    expect(metadata).toMatchObject({
      operationId: "op-timing",
      utteranceId: 4,
      authorityEpoch: 2,
      phase: "released",
      isolated: true,
      tool: "radio_scene",
      inputBytes: Buffer.byteLength(input),
      instructionsBytes: Buffer.byteLength("PRIVATE-INSTRUCTIONS-é"),
      toolsBytes: 2,
      outcome: kind === "cancelled" ? "cancelled" : "success",
    });
    expect(metadata.requestId).toEqual(expect.any(String));
    expect(metadata.enqueueAtMonotonicMs).toBeGreaterThanOrEqual(
      metadata.startedAtMonotonicMs,
    );
    expect(metadata.responseCreatedAfterEnqueueMs).toBeGreaterThanOrEqual(0);
    expect(metadata.firstArgumentsAfterEnqueueMs).toBeGreaterThanOrEqual(
      metadata.responseCreatedAfterEnqueueMs,
    );
    expect(metadata.settledAfterEnqueueMs).toBeGreaterThanOrEqual(
      metadata.firstArgumentsAfterEnqueueMs,
    );
    expect(JSON.stringify(metadata)).not.toMatch(
      /PRIVATE|OUTPUT|fake-access|fake-ephemeral/,
    );
  });
});

it("keeps the real credential reader outside the transport fixture suite", async () => {
  expect(vi.isMockFunction(credentials.readAccessToken)).toBe(false);
  const f = await fixture();
  if (process.platform === "darwin" || process.platform === "win32") {
    await expect(credentials.readAccessToken(f.path)).resolves.toBe(
      "fake-access",
    );
  } else {
    await expect(credentials.readAccessToken(f.path)).rejects.toThrow(
      "OPENAI_SOURCE_UNSAFE",
    );
  }
});

it("normalizes response transcript deltas and resets for the next response", () => {
  const provider = new OpenAIProvider("unused-offline-fixture");
  const transcript = vi.fn((_event: unknown) => true);
  provider.onNativeTranscript(transcript);
  provider.onNativeResponse(() => true);
  const conn = {
    bound: "op",
    responseId: "r1",
    transcriptText: "",
    retirement: createRetirement("attachment"),
    calls: new Set<string>(),
  };
  const deliver = (event: object) =>
    Reflect.get(provider, "event").call(provider, conn, event);
  deliver({
    type: "response.output_audio_transcript.delta",
    response_id: "r1",
    delta: "Gun",
  });
  deliver({
    type: "response.output_audio_transcript.delta",
    response_id: "r1",
    delta: "fighter One One",
  });
  deliver({
    type: "response.output_audio_transcript.delta",
    response_id: "retired",
    delta: "Wrong",
  });
  deliver({
    type: "response.output_audio_transcript.done",
    response_id: "r1",
    transcript: "Gunfighter One One.",
  });
  deliver({ type: "response.created", response: { id: "r2" } });
  deliver({
    type: "response.output_audio_transcript.delta",
    response_id: "r1",
    delta: "Stale",
  });
  deliver({
    type: "response.output_audio_transcript.delta",
    response_id: "r2",
    delta: "Next response",
  });
  expect(transcript.mock.calls.map(([event]) => event)).toEqual([
    {
      operationId: "op",
      responseId: "r1",
      speaker: "rio",
      text: "Gun",
      final: false,
    },
    {
      operationId: "op",
      responseId: "r1",
      speaker: "rio",
      text: "Gunfighter One One",
      final: false,
    },
    {
      operationId: "op",
      responseId: "r1",
      speaker: "rio",
      text: "Gunfighter One One.",
      final: true,
    },
    {
      operationId: "op",
      responseId: "r2",
      speaker: "rio",
      text: "Next response",
      final: false,
    },
  ]);
});

it.each([
  false,
  true,
])("accepts 4096 supplementary-plane code points in a transcript (final=%s)", (final) => {
  const provider = new OpenAIProvider("unused-offline-fixture");
  const transcript = vi.fn((_event: unknown) => true);
  provider.onNativeTranscript(transcript);
  const conn = {
    bound: "op",
    responseId: "r1",
    transcriptText: "",
    retirement: {},
  };
  const deliver = (event: object) =>
    Reflect.get(provider, "event").call(provider, conn, event);
  const first = final ? "Draft" : "😀".repeat(2048);
  deliver({
    type: "response.output_audio_transcript.delta",
    response_id: "r1",
    delta: first,
  });
  deliver({
    type: final
      ? "response.output_audio_transcript.done"
      : "response.output_audio_transcript.delta",
    response_id: "r1",
    ...(final
      ? { transcript: "😀".repeat(4096) }
      : { delta: "😀".repeat(2048) }),
  });
  expect(transcript.mock.calls.map(([event]) => event)).toEqual([
    {
      operationId: "op",
      responseId: "r1",
      speaker: "rio",
      text: first,
      final: false,
    },
    {
      operationId: "op",
      responseId: "r1",
      speaker: "rio",
      text: "😀".repeat(4096),
      final,
    },
  ]);
});

it.each([
  false,
  true,
])("rejects 4097 supplementary-plane code points before emission (final=%s)", (final) => {
  const provider = new OpenAIProvider("unused-offline-fixture");
  const transcript = vi.fn((_event: unknown) => true);
  provider.onNativeTranscript(transcript);
  const conn = {
    bound: "op",
    responseId: "r1",
    transcriptText: "",
    retirement: {},
  };
  const deliver = (event: object) =>
    Reflect.get(provider, "event").call(provider, conn, event);
  deliver({
    type: "response.output_audio_transcript.delta",
    response_id: "r1",
    delta: final ? "Draft" : "😀".repeat(2048),
  });
  expect(() =>
    deliver({
      type: final
        ? "response.output_audio_transcript.done"
        : "response.output_audio_transcript.delta",
      response_id: "r1",
      ...(final
        ? { transcript: "😀".repeat(4097) }
        : { delta: "😀".repeat(2049) }),
    }),
  ).toThrow("OPENAI_SETUP_FAILED");
  expect(transcript).toHaveBeenCalledTimes(1);
});

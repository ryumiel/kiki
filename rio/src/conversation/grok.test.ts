import { EventEmitter } from "node:events";
import { afterEach, describe, expect, it, vi } from "vitest";
import { CONTRACT_VERSION } from "../contracts/index";

const sockets = vi.hoisted(
  () =>
    [] as Array<{
      emit: (event: string, ...args: unknown[]) => void;
      sent: string[];
      readyState: number;
      terminate: () => void;
    }>,
);
vi.mock("ws", () => ({
  default: class extends EventEmitter {
    static OPEN = 1;
    readyState = 1;
    sent: string[] = [];
    private readonly model: string;
    constructor(url: string) {
      super();
      this.model = new URL(url).searchParams.get("model") ?? "grok-voice-3.0";
      sockets.push(this);
    }
    send(value: string) {
      this.sent.push(value);
      const event = JSON.parse(value);
      if (event.type === "session.update" && event.session.audio) {
        void Promise.resolve().then(() =>
          this.emit(
            "message",
            JSON.stringify({
              type: "session.updated",
              session: { model: this.model, ...event.session },
            }),
          ),
        );
      }
    }
    close() {
      this.readyState = 3;
      this.emit("error", new Error("Handshake aborted"));
      this.emit("close", 1006, Buffer.alloc(0));
    }
    terminate() {
      this.close();
    }
  },
}));

import { GrokProvider } from "./grok";
import { ConversationSession } from "./session";

let session: ConversationSession;
let completionSequence = 0;
function completeResponse(socket: (typeof sockets)[number]): void {
  const response = { id: `fixture-response-${++completionSequence}` };
  socket.emit(
    "message",
    JSON.stringify({ type: "response.created", response }),
  );
  socket.emit("message", JSON.stringify({ type: "response.done", response }));
}

afterEach(async () => {
  await session?.close();
  sockets.length = 0;
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("Grok adapter through shared conversation dispatch", () => {
  it("reports call-ID exhaustion as fatal and requires explicit replacement", async () => {
    vi.useFakeTimers();
    let complete!: (result: { version: string; executed: boolean }) => void;
    const pending = new Promise<{ version: string; executed: boolean }>(
      (resolve) => {
        complete = resolve;
      },
    );
    const core = { sendToolRequest: vi.fn(() => pending) };
    const grok = GrokProvider.create({ apiKey: "fixture-only" });
    const health = vi.fn((ready: boolean) => ({ ready, ...grok.getStatus() }));
    session = new ConversationSession(core, { health });
    const connecting = session.replace(grok);
    await Promise.resolve();
    await Promise.resolve();
    const old = sockets[0];
    old.emit("open");
    await connecting;
    health.mockClear();
    session.submitText("capacity");
    old.emit(
      "message",
      JSON.stringify({
        type: "response.created",
        response: { id: "capacity" },
      }),
    );
    const call = (id: number) =>
      JSON.stringify({
        type: "response.function_call_arguments.done",
        name: "execute_comm",
        response_id: "capacity",
        call_id: `capacity-${id}`,
        arguments: JSON.stringify({ intent: "COMMS.TANKER_REQUEST_REFUEL" }),
      });
    for (let id = 0; id < 1024; id++) old.emit("message", call(id));
    expect(core.sendToolRequest).toHaveBeenCalledTimes(32);
    expect(grok.getStatus().state).toBe("connected");
    old.emit("message", call(1024));
    expect(health).toHaveBeenCalledTimes(1);
    expect(health.mock.results[0].value).toMatchObject({
      ready: false,
      state: "error",
      fatal: true,
      error: expect.stringContaining("restart Rio"),
    });
    expect(session.press({ channel: null })).toBe(false);
    expect(session.isResponding()).toBe(false);
    expect(old.readyState).toBe(3);
    const sent = old.sent.length;
    complete({ version: CONTRACT_VERSION, executed: true });
    old.emit("message", call(1025));
    await vi.advanceTimersByTimeAsync(60_000);
    expect(old.sent).toHaveLength(sent);
    expect(sockets).toHaveLength(1);
    expect(core.sendToolRequest).toHaveBeenCalledTimes(32);
    expect(grok.getStatus().fatal).toBe(true);
    const replacement = session.replace(grok);
    await Promise.resolve();
    await Promise.resolve();
    sockets[1].emit("open");
    await replacement;
    expect(grok.getStatus()).toEqual({
      state: "connected",
      error: null,
      fatal: false,
    });
    expect(session.press({ channel: null })).toBe(true);
  });

  it("reconnects after retiring 129 responses and accepts fresh PTT input", async () => {
    vi.useFakeTimers();
    const health = vi.fn();
    session = new ConversationSession({ sendToolRequest: vi.fn() }, { health });
    const connecting = session.replace(
      GrokProvider.create({ apiKey: "fixture-only" }),
    );
    await Promise.resolve();
    await Promise.resolve();
    const old = sockets[0];
    old.emit("open");
    await connecting;
    health.mockClear();
    for (let i = 0; i < 129; i++) {
      session.submitText(`turn ${i}`);
      const response = { id: `response-${i}`, status: "completed" };
      old.emit(
        "message",
        JSON.stringify({ type: "response.created", response }),
      );
      old.emit("message", JSON.stringify({ type: "response.done", response }));
    }
    expect(health).toHaveBeenCalledWith(false);
    expect(session.press({ channel: null })).toBe(false);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(sockets).toHaveLength(2);
    const fresh = sockets[1];
    fresh.emit("open");
    await vi.advanceTimersByTimeAsync(0);
    expect(health).toHaveBeenLastCalledWith(true);
    expect(session.press({ channel: null })).toBe(true);
    session.appendAudio(Buffer.from("fresh input"));
    expect(session.release()).toBe(true);
    expect(fresh.sent.map((v) => JSON.parse(v).type)).toContain(
      "response.create",
    );
    expect(old.readyState).toBe(3);
  });

  it("caches telemetry while idle and responding, then configures the next turn", async () => {
    session = new ConversationSession({ sendToolRequest: vi.fn() });
    const connecting = session.replace(
      GrokProvider.create({ apiKey: "fixture-only" }),
    );
    await Promise.resolve();
    await Promise.resolve();
    const socket = sockets[0];
    socket.emit("open");
    await connecting;
    socket.sent.length = 0;
    for (let i = 0; i < 20; i++) session.updateState(`idle snapshot ${i}`);
    expect(socket.sent).toEqual([]);
    session.submitText("first turn");
    const updates = () =>
      socket.sent
        .map((v) => JSON.parse(v))
        .filter((v) => v.type === "session.update");
    expect(updates()).toHaveLength(1);
    expect(updates()[0].session.instructions).toContain("idle snapshot 19");
    for (let i = 0; i < 20; i++)
      session.updateState(`responding snapshot ${i}`);
    expect(updates()).toHaveLength(1);
    completeResponse(socket);
    session.submitText("next turn");
    expect(updates()).toHaveLength(2);
    expect(updates()[1].session.instructions).toContain(
      "responding snapshot 19",
    );
  });

  it("captures a long-held PTT baseline at release without mutating the active response", async () => {
    vi.useFakeTimers();
    let latest = "press-time baseline";
    session = new ConversationSession(
      { sendToolRequest: vi.fn() },
      {},
      10_000,
      "dcs",
      () => latest,
    );
    const connecting = session.replace(
      GrokProvider.create({ apiKey: "fixture-only" }),
    );
    await Promise.resolve();
    await Promise.resolve();
    const socket = sockets[0];
    socket.emit("open");
    await connecting;
    socket.sent.length = 0;
    expect(session.press({ channel: null })).toBe(true);
    session.appendAudio(Buffer.from("test audio"));
    await vi.advanceTimersByTimeAsync(15_000);
    latest = "release-time baseline";
    expect(session.release()).toBe(true);
    const events = socket.sent.map((v) => JSON.parse(v));
    expect(
      events.find((v) => v.type === "session.update").session.instructions,
    ).toContain("release-time baseline");
    expect(events.findIndex((v) => v.type === "session.update")).toBeLessThan(
      events.findIndex((v) => v.type === "input_audio_buffer.commit"),
    );
  });

  it("keeps a queued turn's submitted baseline and discards canceled context", async () => {
    const send = vi.fn();
    session = new ConversationSession({ sendToolRequest: send });
    const connecting = session.replace(
      GrokProvider.create({ apiKey: "fixture-only" }),
    );
    await Promise.resolve();
    await Promise.resolve();
    const socket = sockets[0];
    socket.emit("open");
    await connecting;
    socket.sent.length = 0;
    session.updateState("first baseline");
    session.submitText("Fuel, altitude and radio status?");
    session.updateState("second baseline");
    session.submitText("queued question");
    session.updateContext({ channel: null, state: "later cache" });
    const updates = () =>
      socket.sent
        .map((v) => JSON.parse(v))
        .filter((v) => v.type === "session.update");
    expect(updates()).toHaveLength(1);
    expect(updates()[0].session.instructions).toContain("first baseline");
    completeResponse(socket);
    expect(updates()).toHaveLength(2);
    expect(send).not.toHaveBeenCalled();
    expect(updates()[1].session.instructions).toContain("second baseline");
    expect(updates()[1].session.instructions).not.toContain("later cache");
    session.updateState("canceled baseline");
    session.submitText("cancel this queue entry");
    session.interrupt();
    completeResponse(socket);
    expect(updates()).toHaveLength(2);
  });

  it("preserves session preferences and PCM while using the validated tool/result path", async () => {
    const core = {
      sendToolRequest: vi.fn(async () => ({
        version: CONTRACT_VERSION,
        executed: true,
        trace_id: "core-id",
      })),
    };
    const grok = GrokProvider.create({
      apiKey: "fixture-only",
      model: "test-model",
      voice: "Ara",
    });
    session = new ConversationSession(core);
    const connected = session.replace(grok);
    await Promise.resolve();
    await Promise.resolve();
    const socket = sockets[0];
    socket.emit("open");
    await connected;
    const config = socket.sent
      .map((v) => JSON.parse(v))
      .find((v) => v.type === "session.update").session;
    expect(config).toMatchObject({
      voice: "Ara",
      turn_detection: { type: null },
    });
    expect(config.tools[0].name).toBe("execute_comm");
    grok.pcm.append("AA==");
    expect(JSON.parse(socket.sent.at(-1) ?? "{}")).toEqual({
      type: "input_audio_buffer.append",
      audio: "AA==",
    });
    session.submitText("tool request");
    socket.emit(
      "message",
      JSON.stringify({
        type: "response.created",
        response: { id: "grok-response" },
      }),
    );
    const event = {
      type: "response.function_call_arguments.done",
      response_id: "grok-response",
      name: "execute_comm",
      call_id: "grok-call",
      arguments: JSON.stringify({
        intent: "COMMS.TANKER_REQUEST_REFUEL",
        recipient: "Texaco",
      }),
    };
    socket.emit("message", JSON.stringify(event));
    socket.emit("message", JSON.stringify(event));
    await vi.waitFor(() =>
      expect(core.sendToolRequest).toHaveBeenCalledTimes(1),
    );
    await vi.waitFor(() =>
      expect(
        socket.sent.some(
          (v) => JSON.parse(v).item?.type === "function_call_output",
        ),
      ).toBe(true),
    );
    const outputs = socket.sent
      .map((v) => JSON.parse(v))
      .filter((v) => v.item?.type === "function_call_output");
    expect(outputs).toHaveLength(1);
    expect(outputs[0].item.call_id).toBe("grok-call");
    expect(JSON.parse(outputs[0].item.output)).toMatchObject({
      success: true,
      trace_id: "core-id",
    });
  });
  it("disconnect prevents a pending Grok tool result from leaking to a new socket", async () => {
    let resolve!: (value: { version: string; executed: boolean }) => void;
    session = new ConversationSession({
      sendToolRequest: vi.fn(
        () =>
          new Promise<{ version: string; executed: boolean }>((r) => {
            resolve = r;
          }),
      ),
    });
    const grok = GrokProvider.create({ apiKey: "fixture-only" });
    const connected = session.replace(grok);
    await Promise.resolve();
    await Promise.resolve();
    sockets[0].emit("open");
    await connected;
    session.submitText("tool request");
    sockets[0].emit(
      "message",
      JSON.stringify({
        type: "response.created",
        response: { id: "old-tool" },
      }),
    );
    sockets[0].emit(
      "message",
      JSON.stringify({
        type: "response.function_call_arguments.done",
        response_id: "old-tool",
        name: "execute_comm",
        call_id: "old-call",
        arguments: JSON.stringify({ intent: "COMMS.TANKER_REQUEST_REFUEL" }),
      }),
    );
    await session.close();
    resolve({ version: CONTRACT_VERSION, executed: true });
    await Promise.resolve();
    await Promise.resolve();
    expect(
      sockets[0].sent.some(
        (value) => JSON.parse(value).item?.type === "function_call_output",
      ),
    ).toBe(false);
  });
});

it("waits for response completion and all tool results before one continuation", async () => {
  const resolvers: Array<
    (value: { version: string; executed: boolean }) => void
  > = [];
  session = new ConversationSession({
    sendToolRequest: vi.fn(
      () =>
        new Promise<{ version: string; executed: boolean }>((resolve) =>
          resolvers.push(resolve),
        ),
    ),
  });
  const grok = GrokProvider.create({ apiKey: "fixture-only" });
  const connecting = session.replace(grok);
  await Promise.resolve();
  await Promise.resolve();
  const socket = sockets[0];
  socket.emit("open");
  await connecting;
  session.submitText("request refuel");
  socket.emit(
    "message",
    JSON.stringify({ type: "response.created", response: { id: "r1" } }),
  );
  for (const call of ["a", "b"])
    socket.emit(
      "message",
      JSON.stringify({
        type: "response.function_call_arguments.done",
        response_id: "r1",
        name: "execute_comm",
        call_id: call,
        arguments: JSON.stringify({ intent: "COMMS.TANKER_REQUEST_REFUEL" }),
      }),
    );
  for (const resolve of resolvers)
    resolve({ version: CONTRACT_VERSION, executed: true });
  await vi.waitFor(() =>
    expect(
      socket.sent.filter(
        (v) => JSON.parse(v).item?.type === "function_call_output",
      ),
    ).toHaveLength(2),
  );
  expect(
    socket.sent.filter((v) => JSON.parse(v).type === "response.create"),
  ).toHaveLength(1);
  socket.emit(
    "message",
    JSON.stringify({ type: "response.done", response: { id: "r1" } }),
  );
  expect(
    socket.sent.filter((v) => JSON.parse(v).type === "response.create"),
  ).toHaveLength(2);
  socket.emit(
    "message",
    JSON.stringify({ type: "response.done", response: { id: "r1" } }),
  );
  expect(grok.getIsResponding()).toBe(true);
});

it("PTT interruption suppresses audio locally and queues one turn without wire cancellation", async () => {
  session = new ConversationSession({ sendToolRequest: vi.fn() });
  const grok = GrokProvider.create({ apiKey: "fixture-only" });
  const audio = vi.fn();
  grok.pcm.onAudio(audio);
  const connecting = session.replace(grok);
  await Promise.resolve();
  await Promise.resolve();
  const socket = sockets[0];
  socket.emit("open");
  await connecting;
  session.submitText("speak");
  socket.emit(
    "message",
    JSON.stringify({ type: "response.created", response: { id: "old" } }),
  );
  session.press({ channel: null });
  session.appendAudio(Buffer.from([0, 0]));
  session.release();
  expect(
    socket.sent.filter((v) => JSON.parse(v).type === "response.cancel"),
  ).toHaveLength(0);
  expect(
    socket.sent.filter((v) => JSON.parse(v).type === "response.create"),
  ).toHaveLength(1);
  socket.emit(
    "message",
    JSON.stringify({
      type: "response.output_audio.delta",
      response_id: "old",
      delta: "AAA=",
    }),
  );
  expect(audio).not.toHaveBeenCalled();
  socket.emit(
    "message",
    JSON.stringify({ type: "response.done", response: { id: "old" } }),
  );
  expect(
    socket.sent.filter((v) => JSON.parse(v).type === "response.create"),
  ).toHaveLength(2);
  socket.emit(
    "message",
    JSON.stringify({ type: "response.created", response: { id: "new" } }),
  );
  socket.emit(
    "message",
    JSON.stringify({
      type: "response.output_audio.delta",
      response_id: "old",
      delta: "AAA=",
    }),
  );
  socket.emit(
    "message",
    JSON.stringify({
      type: "response.output_audio.delta",
      response_id: "new",
      delta: "BAA=",
    }),
  );
  expect(audio).toHaveBeenCalledExactlyOnceWith("BAA=", expect.any(String));
});

it.each([
  "close",
  "replace",
])("%s settles an in-flight provider connection", async (action) => {
  session = new ConversationSession({ sendToolRequest: vi.fn() });
  const initial = session.replace(
    GrokProvider.create({ apiKey: "fixture-only" }),
  );
  const rejected = expect(initial).rejects.toThrow(
    "Provider connection cancelled",
  );
  await Promise.resolve();
  await Promise.resolve();
  expect(sockets).toHaveLength(1);
  if (action === "close") await session.close();
  else {
    const replacement = session.replace(
      GrokProvider.create({ apiKey: "fixture-only" }),
    );
    await Promise.resolve();
    await Promise.resolve();
    sockets[1].emit("open");
    await replacement;
  }
  await rejected;
});

it("a missing response.done recycles the connection without cancellation or queued replay", async () => {
  vi.useFakeTimers();
  vi.spyOn(Math, "random").mockReturnValue(0.5);
  session = new ConversationSession({ sendToolRequest: vi.fn() });
  const grok = GrokProvider.create({ apiKey: "fixture-only" });
  const connecting = session.replace(grok);
  await Promise.resolve();
  await Promise.resolve();
  const socket = sockets[0];
  socket.emit("open");
  await connecting;
  session.submitText("first");
  session.submitText("queued");
  await vi.advanceTimersByTimeAsync(30_000);
  expect(socket.readyState).toBe(3);
  expect(
    socket.sent.filter((v) => JSON.parse(v).type === "response.cancel"),
  ).toHaveLength(0);
  expect(
    socket.sent.filter((v) => JSON.parse(v).type === "response.create"),
  ).toHaveLength(1);
  await vi.advanceTimersByTimeAsync(4000);
  expect(sockets).toHaveLength(2);
  sockets[1].emit("open");
  await Promise.resolve();
  expect(
    sockets[1].sent.some((v) => JSON.parse(v).type === "response.create"),
  ).toBe(false);
});

it("the Grok held-input deadline notifies the status owner exactly once", async () => {
  vi.useFakeTimers();
  const inputEnded = vi.fn();
  const done = vi.fn();
  session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    { inputEnded, done },
  );
  const connecting = session.replace(
    GrokProvider.create({ apiKey: "fixture-only" }),
  );
  await Promise.resolve();
  await Promise.resolve();
  sockets[0].emit("open");
  await connecting;
  expect(session.press({ channel: null })).toBe(true);
  await vi.advanceTimersByTimeAsync(20_000);
  expect(session.isPressed()).toBe(false);
  expect(inputEnded).toHaveBeenCalledTimes(1);
  expect(done).not.toHaveBeenCalled();
  session.release();
  expect(inputEnded).toHaveBeenCalledTimes(1);
  expect(session.press({ channel: null })).toBe(true);
  session.cancelInput();
  expect(inputEnded).toHaveBeenCalledTimes(2);
});

it.each([
  "deadline",
  "capture-close",
  "queued-turn",
])("%s discards abandoned PCM before another turn", async (cause) => {
  vi.useFakeTimers();
  vi.spyOn(Math, "random").mockReturnValue(0.5);
  session = new ConversationSession({ sendToolRequest: vi.fn() });
  const grok = GrokProvider.create({ apiKey: "fixture-only" });
  const connecting = session.replace(grok);
  await Promise.resolve();
  await Promise.resolve();
  const old = sockets[0];
  old.emit("open");
  await connecting;
  if (cause === "queued-turn") session.submitText("previous response");
  expect(session.press({ channel: null })).toBe(true);
  session.appendAudio(Buffer.from("abandoned"));
  if (cause === "deadline") await vi.advanceTimersByTimeAsync(20_000);
  else if (cause === "capture-close") session.cancelInput();
  else {
    session.release();
    expect(session.press({ channel: null })).toBe(false);
  }
  expect(old.readyState).toBe(3);
  expect(session.press({ channel: null })).toBe(false);
  expect(old.sent.map((v) => JSON.parse(v).type)).not.toContain(
    "input_audio_buffer.commit",
  );
  await vi.advanceTimersByTimeAsync(4000);
  expect(sockets).toHaveLength(2);
  const next = sockets[1];
  next.emit("open");
  await Promise.resolve();
  expect(session.press({ channel: null })).toBe(true);
  session.appendAudio(Buffer.from("fresh"));
  expect(session.release()).toBe(true);
  const media = next.sent
    .map((v) => JSON.parse(v))
    .filter((v) => v.type.startsWith("input_audio_buffer."));
  expect(media).toEqual([
    {
      type: "input_audio_buffer.append",
      audio: Buffer.from("fresh").toString("base64"),
    },
    { type: "input_audio_buffer.commit" },
  ]);
});

it("discards old-player PCM before accepting fresh input after a seat change", async () => {
  vi.useFakeTimers();
  vi.spyOn(Math, "random").mockReturnValue(0.5);
  const inputEnded = vi.fn();
  session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    { inputEnded },
  );
  const grok = GrokProvider.create({ apiKey: "fixture-only" });
  const updateContext = vi.spyOn(grok, "updateContext");
  const connecting = session.replace(grok);
  await Promise.resolve();
  await Promise.resolve();
  const old = sockets[0];
  old.emit("open");
  await connecting;
  const snapshot = (player: number) => {
    const binding = {
      core_instance_id: "core",
      generation: 1,
      mission_id: "mission",
      player_revision: player,
    };
    return {
      version: 1 as const,
      context_protocol: 1 as const,
      binding,
      lifecycle: {
        ...binding,
        status: "active" as const,
        producer_epoch: "epoch",
        reason:
          player === 1 ? ("confirmed" as const) : ("player_changed" as const),
        reference_revision: player,
      },
      observation_id: `core:${player}`,
      aircraft: null,
      sources: [],
      reference_revision: player,
    };
  };
  session.updateLifecycle(snapshot(1));
  expect(session.press({ channel: null })).toBe(true);
  session.appendAudio(Buffer.from("old-player"));
  expect(old.sent.map((v) => JSON.parse(v))).toContainEqual({
    type: "input_audio_buffer.append",
    audio: Buffer.from("old-player").toString("base64"),
  });
  session.updateLifecycle(snapshot(2));
  expect(session.release()).toBe(false);
  expect(inputEnded).toHaveBeenCalledExactlyOnceWith(false);
  expect(old.readyState).toBe(3);
  expect(session.press({ channel: null })).toBe(false);
  expect(old.sent.map((v) => JSON.parse(v).type)).not.toContain(
    "input_audio_buffer.commit",
  );
  await vi.advanceTimersByTimeAsync(4000);
  expect(sockets).toHaveLength(2);
  const next = sockets[1];
  next.emit("open");
  await Promise.resolve();
  expect(session.press({ channel: null })).toBe(true);
  session.appendAudio(Buffer.from("new-player"));
  expect(session.release()).toBe(true);
  expect(updateContext).toHaveBeenLastCalledWith(
    expect.objectContaining({ binding: snapshot(2).binding }),
  );
  expect(
    next.sent
      .map((v) => JSON.parse(v))
      .filter((v) => v.type.startsWith("input_audio_buffer.")),
  ).toEqual([
    {
      type: "input_audio_buffer.append",
      audio: Buffer.from("new-player").toString("base64"),
    },
    { type: "input_audio_buffer.commit" },
  ]);
});

it("completion observes a queued PCM response before publishing terminal idle", async () => {
  const states: boolean[] = [];
  session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    {
      done: () => states.push(session.isResponding()),
    },
  );
  const connecting = session.replace(
    GrokProvider.create({ apiKey: "fixture-only" }),
  );
  await Promise.resolve();
  await Promise.resolve();
  const socket = sockets[0];
  socket.emit("open");
  await connecting;
  session.submitText("first");
  session.press({ channel: null });
  session.appendAudio(Buffer.from("queued"));
  session.release();
  completeResponse(socket);
  expect(states).toEqual([true]);
  expect(
    socket.sent.filter(
      (v) => JSON.parse(v).type === "input_audio_buffer.commit",
    ),
  ).toHaveLength(1);
  completeResponse(socket);
  expect(states).toEqual([true, false]);
});

it.each([
  "interrupted",
  "queued",
])("%s response errors recover without stale output or queued replay", async (mode) => {
  vi.useFakeTimers();
  vi.spyOn(Math, "random").mockReturnValue(0.5);
  const core = {
    sendToolRequest: vi.fn(async () => ({
      version: CONTRACT_VERSION,
      executed: true,
    })),
  };
  const audio = vi.fn();
  const text = vi.fn();
  const grok = GrokProvider.create({ apiKey: "fixture-only" });
  grok.pcm.onAudio(audio);
  session = new ConversationSession(core, { transcript: text });
  const connecting = session.replace(grok);
  await Promise.resolve();
  await Promise.resolve();
  const old = sockets[0];
  old.emit("open");
  await connecting;
  session.submitText("first");
  old.emit(
    "message",
    JSON.stringify({ type: "response.created", response: { id: "old" } }),
  );
  if (mode === "interrupted") session.interrupt();
  else session.submitText("never replay this queued text");
  old.emit(
    "message",
    JSON.stringify({ type: "error", error: { message: "fixture failure" } }),
  );
  expect(old.readyState).toBe(3);
  expect(session.press({ channel: null })).toBe(false);
  await vi.advanceTimersByTimeAsync(4000);
  const fresh = sockets[1];
  fresh.emit("open");
  await Promise.resolve();
  expect(fresh.sent.map((v) => JSON.parse(v).type)).not.toContain(
    "response.create",
  );
  session.submitText("fresh turn");
  fresh.emit(
    "message",
    JSON.stringify({ type: "response.created", response: { id: "fresh" } }),
  );
  fresh.emit(
    "message",
    JSON.stringify({
      type: "response.output_audio.delta",
      response_id: "fresh",
      delta: "AAA=",
    }),
  );
  fresh.emit(
    "message",
    JSON.stringify({
      type: "response.output_audio_transcript.done",
      response_id: "fresh",
      text: "fresh response",
    }),
  );
  fresh.emit(
    "message",
    JSON.stringify({
      type: "response.function_call_arguments.done",
      response_id: "fresh",
      call_id: "fresh-call",
      name: "execute_comm",
      arguments: JSON.stringify({ intent: "COMMS.TANKER_REQUEST_REFUEL" }),
    }),
  );
  await vi.waitFor(() => expect(core.sendToolRequest).toHaveBeenCalledTimes(1));
  expect(audio).toHaveBeenCalledExactlyOnceWith("AAA=", expect.any(String));
  expect(text).toHaveBeenCalledExactlyOnceWith("fresh response", "kiki", true);
  fresh.emit(
    "message",
    JSON.stringify({ type: "response.done", response: { id: "fresh" } }),
  );
  expect(
    fresh.sent
      .filter((v) => JSON.parse(v).item?.type === "message")
      .map((v) => JSON.parse(v).item.content[0].text),
  ).toEqual(["fresh turn"]);
});

it.each([
  false,
  true,
])("pending Core results retain processing and settle after interruption=%s", async (interrupted) => {
  let resolve!: (value: { version: string; executed: boolean }) => void;
  const core = {
    sendToolRequest: vi.fn(
      () =>
        new Promise<{ version: string; executed: boolean }>((r) => {
          resolve = r;
        }),
    ),
  };
  const busy: boolean[] = [];
  session = new ConversationSession(core, {
    done: () => busy.push(session.isResponding()),
  });
  const connecting = session.replace(
    GrokProvider.create({ apiKey: "fixture-only" }),
  );
  await Promise.resolve();
  await Promise.resolve();
  const socket = sockets[0];
  socket.emit("open");
  await connecting;
  session.submitText("tool turn");
  socket.emit(
    "message",
    JSON.stringify({
      type: "response.created",
      response: { id: "slow-response" },
    }),
  );
  socket.emit(
    "message",
    JSON.stringify({
      type: "response.function_call_arguments.done",
      response_id: "slow-response",
      call_id: "slow-tool",
      name: "execute_comm",
      arguments: JSON.stringify({ intent: "COMMS.TANKER_REQUEST_REFUEL" }),
    }),
  );
  await vi.waitFor(() => expect(core.sendToolRequest).toHaveBeenCalledTimes(1));
  socket.emit(
    "message",
    JSON.stringify({
      type: "response.done",
      response: { id: "slow-response", status: "completed" },
    }),
  );
  expect(busy).toEqual([true]);
  if (interrupted) session.interrupt();
  resolve({ version: CONTRACT_VERSION, executed: true });
  await vi.waitFor(() =>
    expect(
      socket.sent.filter(
        (v) => JSON.parse(v).item?.type === "function_call_output",
      ),
    ).toHaveLength(1),
  );
  expect(
    socket.sent.filter((v) => JSON.parse(v).type === "response.create"),
  ).toHaveLength(interrupted ? 1 : 2);
  if (!interrupted) {
    expect(busy).toEqual([true]);
    completeResponse(socket);
  }
  expect(busy).toEqual([true, false]);
});

it("valid current PCM renews inactivity but stale and malformed events do not", async () => {
  vi.useFakeTimers();
  session = new ConversationSession({ sendToolRequest: vi.fn() });
  const connecting = session.replace(
    GrokProvider.create({ apiKey: "fixture-only" }),
  );
  await Promise.resolve();
  await Promise.resolve();
  const socket = sockets[0];
  socket.emit("open");
  await connecting;
  session.submitText("count slowly");
  socket.emit("message", JSON.stringify({ type: "response.done" }));
  socket.emit(
    "message",
    JSON.stringify({
      type: "response.done",
      response: { id: "unexpected-before-created" },
    }),
  );
  socket.emit(
    "message",
    JSON.stringify({ type: "response.created", response: { id: "current" } }),
  );
  const audio = (id: string, delta: string) =>
    socket.emit(
      "message",
      JSON.stringify({
        type: "response.output_audio.delta",
        response_id: id,
        delta,
      }),
    );
  await vi.advanceTimersByTimeAsync(20_000);
  audio("current", Buffer.alloc(960).toString("base64"));
  await vi.advanceTimersByTimeAsync(20_000);
  expect(socket.readyState).toBe(1);
  audio("other", Buffer.alloc(960).toString("base64"));
  audio("current", "not-valid-base64");
  socket.emit(
    "message",
    JSON.stringify({ type: "response.done", response: { id: "other" } }),
  );
  await vi.advanceTimersByTimeAsync(10_000);
  expect(socket.readyState).toBe(3);
});

it("repeated interruption cannot renew retirement after recent audio progress", async () => {
  vi.useFakeTimers();
  session = new ConversationSession({ sendToolRequest: vi.fn() });
  const grok = GrokProvider.create({ apiKey: "fixture-only" });
  const connecting = session.replace(grok);
  await Promise.resolve();
  await Promise.resolve();
  const socket = sockets[0];
  socket.emit("open");
  await connecting;
  session.submitText("first");
  socket.emit(
    "message",
    JSON.stringify({ type: "response.created", response: { id: "current" } }),
  );
  await vi.advanceTimersByTimeAsync(20_000);
  socket.emit(
    "message",
    JSON.stringify({
      type: "response.output_audio.delta",
      response_id: "current",
      delta: Buffer.alloc(960).toString("base64"),
    }),
  );
  await vi.advanceTimersByTimeAsync(5_000);
  grok.interrupt();
  await vi.advanceTimersByTimeAsync(20_000);
  grok.interrupt();
  socket.emit(
    "message",
    JSON.stringify({
      type: "response.output_audio.delta",
      response_id: "current",
      delta: Buffer.alloc(960).toString("base64"),
    }),
  );
  await vi.advanceTimersByTimeAsync(5_000);
  expect(socket.readyState).toBe(1);
  await vi.advanceTimersByTimeAsync(5_000);
  expect(socket.readyState).toBe(3);
});

it("malformed nested IDs and rejected oversized tool IDs cannot renew a request", async () => {
  vi.useFakeTimers();
  session = new ConversationSession({ sendToolRequest: vi.fn() });
  const connecting = session.replace(
    GrokProvider.create({ apiKey: "fixture-only" }),
  );
  await Promise.resolve();
  await Promise.resolve();
  const socket = sockets[0];
  socket.emit("open");
  await connecting;
  session.submitText("first");
  for (const id of [{ payload: "not an ID" }, 123, "", "x".repeat(257)]) {
    socket.emit(
      "message",
      JSON.stringify({ type: "response.created", response: { id } }),
    );
  }
  socket.emit(
    "message",
    JSON.stringify({ type: "response.created", response: { id: "current" } }),
  );
  await vi.advanceTimersByTimeAsync(20_000);
  for (let i = 0; i < 3; i++)
    socket.emit(
      "message",
      JSON.stringify({
        type: "response.function_call_arguments.done",
        response_id: "current",
        name: "execute_comm",
        call_id: "x".repeat(257),
        arguments: "{}",
      }),
    );
  await vi.advanceTimersByTimeAsync(10_000);
  expect(socket.readyState).toBe(3);
});

it("binds media to request tokens and settles A before a queued B starts", async () => {
  session = new ConversationSession({ sendToolRequest: vi.fn() });
  const grok = GrokProvider.create({ apiKey: "fixture-only" });
  const events: unknown[][] = [];
  grok.pcm.onRequest((token) => events.push(["request", token]));
  grok.pcm.onAudio((audio, token) => events.push(["audio", token, audio]));
  grok.pcm.onAudioDone((token) => events.push(["final", token]));
  grok.pcm.onGenerationDone((token, outcome) =>
    events.push(["done", token, outcome]),
  );
  const connected = session.replace(grok);
  await Promise.resolve();
  await Promise.resolve();
  const socket = sockets[0];
  socket.emit("open");
  await connected;
  grok.submitTurn("A");
  const a = events[0][1];
  grok.submitTurn("B");
  socket.emit(
    "message",
    JSON.stringify({ type: "response.output_audio.delta", delta: "AAA=" }),
  );
  socket.emit(
    "message",
    JSON.stringify({ type: "response.created", response: { id: "a" } }),
  );
  socket.emit(
    "message",
    JSON.stringify({
      type: "response.output_audio.delta",
      response_id: "a",
      delta: "AAA=",
    }),
  );
  socket.emit(
    "message",
    JSON.stringify({ type: "response.output_audio.done", response_id: "a" }),
  );
  socket.emit(
    "message",
    JSON.stringify({
      type: "response.done",
      response: { id: "a", status: "completed" },
    }),
  );
  const b = events.at(-1)?.[1];
  expect(b).not.toBe(a);
  expect(events).toEqual([
    ["request", a],
    ["audio", a, "AAA="],
    ["final", a],
    ["done", a, "completed"],
    ["request", b],
  ]);
  socket.emit(
    "message",
    JSON.stringify({ type: "response.created", response: { id: "a" } }),
  );
  socket.emit(
    "message",
    JSON.stringify({ type: "response.created", response: { id: "b" } }),
  );
  socket.emit(
    "message",
    JSON.stringify({ type: "response.output_audio.done", response_id: "a" }),
  );
  socket.emit(
    "message",
    JSON.stringify({
      type: "response.output_audio.delta",
      response_id: "b",
      delta: "AAA=",
    }),
  );
  expect(events.at(-1)).toEqual(["audio", b, "AAA="]);
});

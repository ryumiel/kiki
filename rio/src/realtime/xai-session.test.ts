import { EventEmitter } from "node:events";
import { afterEach, expect, it, vi } from "vitest";
import { XaiRealtimeClient } from "./xai-realtime";
import { resolveXaiModel } from "./xai-session";

const logger = vi.hoisted(() => ({
  info: vi.fn(),
  warn: vi.fn(),
  error: vi.fn(),
  debug: vi.fn(),
  fatal: vi.fn(),
}));
vi.mock("../logging", () => ({ createLogger: () => logger }));

function failures() {
  return logger.warn.mock.calls
    .filter((call) => call[1] === "Session setup failed")
    .map((call) => call[0]);
}

const sockets = vi.hoisted(
  () =>
    [] as Array<
      EventEmitter & {
        url: string;
        sent: Array<Record<string, unknown>>;
        readyState: number;
      }
    >,
);
vi.mock("ws", () => ({
  default: class extends EventEmitter {
    static OPEN = 1;
    readyState = 1;
    sent: Array<Record<string, unknown>> = [];
    constructor(readonly url: string) {
      super();
      sockets.push(this);
    }
    send(data: string) {
      this.sent.push(JSON.parse(data));
    }
    close() {
      this.readyState = 3;
    }
    terminate() {
      this.close();
    }
  },
}));
const clients: XaiRealtimeClient[] = [];
afterEach(async () => {
  for (const client of clients.splice(0)) await client.disconnect();
  sockets.length = 0;
  vi.useRealTimers();
  vi.clearAllMocks();
});
function setup(model?: string, reasoningEffort?: "high" | "none") {
  const client = new XaiRealtimeClient({
    apiKey: "fixture-only",
    model,
    reasoningEffort,
  });
  clients.push(client);
  const connecting = client.connect();
  const socket = sockets.at(-1);
  if (!socket) throw new Error("Missing socket");
  socket.emit("open");
  const configuration = socket.sent[0].session as Record<string, unknown>;
  const session: Record<string, unknown> = {
    model: "grok-voice-3.0",
    ...configuration,
  };
  const ack = (value: unknown = session) =>
    socket.emit(
      "message",
      Buffer.from(JSON.stringify({ type: "session.updated", session: value })),
    );
  return { client, socket, connecting, session, ack };
}
it("accepts the observed client-controlled manual acknowledgment", async () => {
  const { session, ack, connecting, client } = setup();
  const turn = {
    type: "client_controlled",
    threshold: 0.85,
    silence_duration_ms: 500,
    prefix_padding_ms: 333,
  };
  const audio = session.audio as { input: object; output: object };
  ack({
    ...session,
    turn_detection: turn,
    audio: { ...audio, input: { ...audio.input, turn_detection: turn } },
  });
  await connecting;
  expect(client.getStatus().state).toBe("connected");
});
it.each([
  null,
  {},
  { type: null },
  { type: "client_controlled" },
])("preserves manual acknowledgment compatibility: %j", async (turn) => {
  const { session, ack, connecting } = setup();
  ack({ ...session, turn_detection: turn });
  await connecting;
  expect(failures()).toEqual([]);
});
it.each([
  undefined,
  [],
  "client_controlled",
  false,
  0,
  { type: "server_vad" },
  { type: "semantic_vad" },
  { type: "unknown" },
  { type: [] },
  { type: {} },
  { type: 3 },
])("rejects unsupported or malformed manual modes: %j", async (turn) => {
  const { session, ack, connecting, client } = setup();
  const rejected = expect(connecting).rejects.toThrow("does not match");
  ack({ ...session, turn_detection: turn });
  await rejected;
  expect(client.getStatus()).toMatchObject({ state: "error", fatal: true });
  expect(failures()).toHaveLength(1);
});
it.each([
  { type: "server_vad" },
  [],
  "client_controlled",
])("rejects a conflicting or malformed nested turn mode: %j", async (turn) => {
  const { session, ack, connecting } = setup();
  const audio = session.audio as { input: object; output: object };
  const rejected = expect(connecting).rejects.toThrow("does not match");
  ack({
    ...session,
    audio: { ...audio, input: { ...audio.input, turn_detection: turn } },
  });
  await rejected;
  expect(failures()[0]).toMatchObject({
    mismatches: [
      { path: expect.stringMatching(/^audio.input.turn_detection/) },
    ],
  });
});
it("pins the default model and admits no input or response before verified readiness", async () => {
  const { client, socket, connecting, ack } = setup();
  expect(new URL(socket.url).searchParams.get("model")).toBe("grok-voice-3.0");
  expect(socket.sent[0].session).not.toHaveProperty("model");
  expect(socket.sent[0].session).toMatchObject({
    voice: "Sal",
    reasoning: { effort: "high" },
  });
  expect(client.getStatus().state).toBe("connecting");
  client.sendText("early");
  client.sendAudio("AAA=");
  client.commitAndRespond();
  client.commitAudio();
  expect(socket.sent).toHaveLength(1);
  ack();
  await connecting;
  expect(client.getStatus().state).toBe("connected");
  client.sendText("ready");
  expect(socket.sent.at(-1)?.type).toBe("response.create");
});
it("sends configured reasoning and permits the latest alias to resolve to a version", async () => {
  const { socket, session, ack, connecting } = setup(
    "grok-voice-latest",
    "none",
  );
  expect(new URL(socket.url).searchParams.get("model")).toBe(
    "grok-voice-latest",
  );
  expect(session.reasoning).toEqual({ effort: "none" });
  ack();
  await connecting;
});
it.each([
  ["model", (s: Record<string, unknown>) => ({ ...s, model: "other-model" })],
  [
    "reasoning",
    (s: Record<string, unknown>) => ({ ...s, reasoning: { effort: "none" } }),
  ],
  [
    "instructions",
    (s: Record<string, unknown>) => ({ ...s, instructions: "different" }),
  ],
  [
    "format",
    (s: Record<string, unknown>) => ({
      ...s,
      audio: { output: { format: { type: "audio/pcm", rate: 48000 } } },
    }),
  ],
  ["tools", (s: Record<string, unknown>) => ({ ...s, tools: [] })],
  [
    "turn mode",
    (s: Record<string, unknown>) => ({
      ...s,
      turn_detection: { type: "server_vad" },
    }),
  ],
  [
    "transport",
    (s: Record<string, unknown>) => ({
      ...s,
      audio: {
        ...(s.audio as object),
        input: {
          format: { type: "audio/pcm", rate: 24000 },
          transport: "binary",
        },
      },
    }),
  ],
  ["malformed", () => null],
])("rejects a mismatched %s acknowledgment without reporting ready", async (_name, change) => {
  const { client, session, ack, connecting } = setup();
  const rejected = expect(connecting).rejects.toThrow("does not match");
  ack(change(session));
  await rejected;
  expect(client.getStatus()).toMatchObject({ state: "error", fatal: true });
});
it("bounds missing acknowledgments independently of the response watchdog", async () => {
  vi.useFakeTimers();
  const { client, connecting } = setup();
  const rejected = expect(connecting).rejects.toThrow(
    "configuration timed out",
  );
  vi.advanceTimersByTime(10_000);
  await rejected;
  expect(client.getStatus().state).toBe("idle");
});
it("settles pending setup on disconnect", async () => {
  vi.useFakeTimers();
  const { client, connecting, ack } = setup();
  const rejected = expect(connecting).rejects.toThrow("cancelled");
  await client.disconnect();
  await rejected;
  ack();
  vi.advanceTimersByTime(20_000);
  expect(client.getStatus().state).toBe("idle");
});
it("fences acknowledgments from a replaced connection generation", async () => {
  const first = setup();
  const rejected = expect(first.connecting).rejects.toThrow("replaced");
  const oldMessage = first.socket.listeners("message")[0];
  const replacement = first.client.connect();
  await rejected;
  const socket = sockets.at(-1);
  if (!socket) throw new Error("Missing replacement");
  socket.emit("open");
  oldMessage(
    Buffer.from(
      JSON.stringify({ type: "session.updated", session: first.session }),
    ),
  );
  expect(first.client.getStatus().state).toBe("connecting");
  const config = socket.sent[0].session as Record<string, unknown>;
  socket.emit(
    "message",
    Buffer.from(
      JSON.stringify({
        type: "session.updated",
        session: { model: "grok-voice-3.0", ...config },
      }),
    ),
  );
  await replacement;
  expect(first.client.getStatus().state).toBe("connected");
});
it("rejects setup on a provider error instead of leaving its promise pending", async () => {
  const { socket, connecting } = setup();
  const rejected = expect(connecting).rejects.toThrow("rejected session");
  socket.emit(
    "message",
    Buffer.from(
      JSON.stringify({ type: "error", error: { code: "invalid_session" } }),
    ),
  );
  await rejected;
});
it("migrates the legacy default and rejects model values containing URL syntax", () => {
  expect(resolveXaiModel("grok-2-realtime")).toBe("grok-voice-3.0");
  expect(resolveXaiModel(" custom-model ")).toBe("custom-model");
  expect(() => resolveXaiModel("model?token=secret")).toThrow(
    "Invalid xAI model",
  );
});

it("accepts the server's nested function-tool acknowledgment representation", async () => {
  const { session, ack, connecting } = setup();
  const tools = session.tools as Array<{ name: string }>;
  ack({
    ...session,
    tools: tools.map((tool) => ({
      type: "function",
      function: { name: tool.name },
    })),
  });
  await connecting;
});

it("settles pending configuration when input abort resets the connection", async () => {
  const { client, connecting } = setup();
  const rejected = expect(connecting).rejects.toThrow("connection reset");
  client.abortInput();
  await rejected;
  expect(client.getStatus().state).toBe("idle");
});

it("reports only bounded, allowlisted differences and never copies sensitive payloads", async () => {
  const { client, session, ack, connecting, socket } = setup();
  const secret = "secret-prompt-token-audio-transcript".repeat(5000);
  const rejected = expect(connecting).rejects.toThrow("does not match");
  ack({
    ...session,
    model: secret,
    reasoning: { effort: "none", authorization: secret },
    instructions: secret,
    turn_detection: { type: secret, transcript: secret },
    audio: {
      input: {
        format: { type: secret, rate: 48000 },
        transport: "binary",
        data: secret,
      },
    },
    tools: [{ type: "function", name: secret, parameters: secret }],
    apiKey: secret,
    headers: { Authorization: secret },
  });
  await rejected;
  const record = failures()[0];
  expect(record).toMatchObject({
    setupAttemptId: expect.any(String),
    category: "configuration_mismatch",
    elapsedSetupMs: expect.any(Number),
    mismatches: expect.arrayContaining([
      expect.objectContaining({
        path: "model",
        acknowledged: { kind: "string", length: secret.length },
      }),
      expect.objectContaining({
        path: "instructions",
        expected: {
          equal: false,
          length: expect.any(Number),
          sha256: expect.stringMatching(/^[a-f0-9]{64}$/),
        },
        acknowledged: {
          length: secret.length,
          sha256: expect.stringMatching(/^[a-f0-9]{64}$/),
        },
      }),
      expect.objectContaining({
        path: "audio.input.format.rate",
        acknowledged: { value: 48000 },
      }),
      expect.objectContaining({
        path: "audio.output",
        acknowledged: { kind: "missing" },
      }),
    ]),
  });
  expect(JSON.stringify(record).length).toBeLessThan(4000);
  expect(JSON.stringify(record)).not.toContain("secret-prompt");
  expect(JSON.stringify(record)).not.toContain(session.instructions as string);
  expect(JSON.stringify(record)).not.toContain("fixture-only");
  const open = logger.info.mock.calls.find(
    (call) => call[1] === "WebSocket open; waiting for session configuration",
  );
  expect(open?.[0]).toEqual({ setupAttemptId: record.setupAttemptId });
  socket.emit("close", 1000, Buffer.from(""));
  ack();
  await client.disconnect();
  expect(failures()).toHaveLength(1);
});

it.each([
  ["reasoning", undefined, { kind: "missing" }],
  ["reasoning", [], { kind: "array", length: 0 }],
  ["audio", "bad", { kind: "string", length: 3 }],
  ["turn_detection", undefined, { kind: "missing" }],
  ["turn_detection", [], { kind: "array", length: 0 }],
  ["tools", null, { kind: "null" }],
] as const)("distinguishes missing/malformed %s values", async (path, value, summary) => {
  const { session, ack, connecting } = setup();
  const rejected = expect(connecting).rejects.toThrow("does not match");
  ack({ ...session, [path]: value });
  await rejected;
  expect(failures()[0]).toMatchObject({
    mismatches: [{ path, acknowledged: summary }],
  });
});

it.each([
  "timeout",
  "provider_error",
  "transport_error",
  "connection_closed",
  "handshake_rejected",
])("reports one %s without inventing field mismatches", async (category) => {
  vi.useFakeTimers();
  const { socket, connecting } = setup();
  const rejected = expect(connecting).rejects.toThrow();
  if (category === "timeout") vi.advanceTimersByTime(10_000);
  if (category === "provider_error")
    socket.emit(
      "message",
      Buffer.from(
        JSON.stringify({ type: "error", error: { code: "invalid_session" } }),
      ),
    );
  if (category === "transport_error")
    socket.emit("error", new Error("socket fixture"));
  if (category === "connection_closed")
    socket.emit("close", 1000, Buffer.from(""));
  if (category === "handshake_rejected")
    socket.emit("unexpected-response", {}, { statusCode: 401, resume() {} });
  await rejected;
  expect(failures()).toHaveLength(1);
  expect(failures()[0]).toMatchObject({
    category,
    elapsedSetupMs: category === "timeout" ? 10_000 : expect.any(Number),
  });
  expect(failures()[0]).not.toHaveProperty("mismatches");
});

it("ignores retired failure handlers and does not diagnose a successful setup", async () => {
  const first = setup();
  const oldMessage = first.socket.listeners("message")[0];
  const oldError = first.socket.listeners("error")[0];
  const rejected = expect(first.connecting).rejects.toThrow("replaced");
  const replacement = first.client.connect();
  await rejected;
  expect(failures()).toHaveLength(1);
  const firstAttempt = failures()[0].setupAttemptId;
  expect(failures()[0].category).toBe("replaced");
  const socket = sockets.at(-1);
  if (!socket) throw new Error("Missing replacement");
  socket.emit("open");
  oldMessage(
    Buffer.from(JSON.stringify({ type: "session.updated", session: null })),
  );
  oldError(new Error("retired"));
  expect(failures()).toHaveLength(1);
  const config = socket.sent[0].session as Record<string, unknown>;
  socket.emit(
    "message",
    Buffer.from(
      JSON.stringify({
        type: "session.updated",
        session: { ...config, model: "grok-voice-3.0" },
      }),
    ),
  );
  await replacement;
  await first.client.disconnect();
  expect(failures()).toHaveLength(1);
  const attempts = logger.info.mock.calls.filter(
    (call) => call[1] === "WebSocket open; waiting for session configuration",
  );
  expect(attempts[1][0].setupAttemptId).not.toBe(firstAttempt);
});

it.each([
  "provider",
  "transport",
  "close",
  "malformed",
])("keeps sensitive %s setup data out of logs, including trailing events", async (kind) => {
  vi.useFakeTimers();
  const { socket, connecting } = setup();
  const secret = "private-credential-prompt-audio-transcript";
  const rejected = expect(connecting).rejects.toThrow();
  if (kind === "provider")
    socket.emit(
      "message",
      Buffer.from(
        JSON.stringify({
          type: "error",
          error: { message: secret, session: { instructions: secret } },
        }),
      ),
    );
  if (kind === "transport") {
    socket.emit("error", new Error(secret));
    socket.emit("error", new Error(secret));
    socket.emit("close", 1000, Buffer.from(secret));
  }
  if (kind === "close") socket.emit("close", 1000, Buffer.from(secret));
  if (kind === "malformed") {
    socket.emit("message", Buffer.from(`{"instructions":"${secret}`));
    vi.advanceTimersByTime(10_000);
  }
  await rejected;
  expect(failures()).toHaveLength(1);
  expect(
    JSON.stringify(
      Object.values(logger).flatMap((method) => method.mock.calls),
    ),
  ).not.toContain(secret);
});

it.each([
  "duplicate",
  "unknown",
  "malformed",
])("preserves rejection of %s tools", async (kind) => {
  const { session, ack, connecting } = setup();
  const tools = session.tools as Array<{ type: string; name: string }>;
  const rejected = expect(connecting).rejects.toThrow("does not match");
  const changed = [...tools];
  if (kind === "duplicate") changed[1] = changed[0];
  if (kind === "unknown") changed[0] = { type: "function", name: "unknown" };
  if (kind === "malformed") changed[0] = { type: "other", name: tools[0].name };
  ack({ ...session, tools: changed });
  await rejected;
  expect(failures()[0]).toMatchObject({ mismatches: [{ path: "tools" }] });
});

import { EventEmitter } from "node:events";
import { afterEach, expect, it, vi } from "vitest";
import { XaiRealtimeClient } from "./xai-realtime";
import { resolveXaiModel } from "./xai-session";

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
it("pins the default model and admits no input or response before verified readiness", async () => {
  const { client, socket, connecting, ack } = setup();
  expect(new URL(socket.url).searchParams.get("model")).toBe("grok-voice-3.0");
  expect(socket.sent[0].session).not.toHaveProperty("model");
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

import { describe, expect, it, vi } from "vitest";
import WebSocket from "ws";
import type { ReconnectBackoff } from "../transport/reconnect-backoff";
import { XaiRealtimeClient } from "./xai-realtime";

const { playbackCases } =
  require("../../tests/fixtures/playback-checkpoints.ts") as {
    playbackCases: { known: { samples: number; endMs: number }; unknown: null };
  };

vi.mock("ws", () => {
  const MockWebSocket = vi.fn();
  Object.defineProperties(MockWebSocket, {
    OPEN: { value: 1 },
    CLOSED: { value: 3 },
  });
  MockWebSocket.prototype.readyState = 1;
  MockWebSocket.prototype.send = vi.fn();
  MockWebSocket.prototype.close = vi.fn();
  MockWebSocket.prototype.terminate = vi.fn();
  MockWebSocket.prototype.on = vi.fn();
  MockWebSocket.prototype.removeAllListeners = vi.fn();
  return { default: MockWebSocket };
});

type MockSocket = WebSocket & {
  readyState: number;
  send: ReturnType<typeof vi.fn>;
};
type XaiRealtimeInternals = {
  ws: MockSocket | null;
  state: "connected" | "connecting" | "idle" | "error";
  isResponding: boolean;
  pendingCommit: boolean;
  backoff: ReconnectBackoff;
  lastErrorFatal: boolean;
  sendSessionConfig(): void;
  handleMessage(data: string): void;
  scheduleReconnectRetry(): void;
};

function asInternals(client: XaiRealtimeClient): XaiRealtimeInternals {
  return client as unknown as XaiRealtimeInternals;
}

/**
 * Test-only helper: reach into ReconnectBackoff's private reconnectTimer
 * field to replicate the pre-refactor `internals.reconnectTimer !== null`
 * check, without widening the production class's public surface.
 */
function hasPendingReconnectTimer(backoff: ReconnectBackoff): boolean {
  return (
    (backoff as unknown as { reconnectTimer: unknown }).reconnectTimer !== null
  );
}

type MockEventHandlers = Record<string, (...args: unknown[]) => void>;

function installMockSocketFactory(): MockEventHandlers {
  const handlers: MockEventHandlers = {};
  vi.mocked(WebSocket).mockImplementation(function (this: WebSocket) {
    const socket = this as unknown as {
      readyState: number;
      send: unknown;
      close: unknown;
      terminate: unknown;
      on: unknown;
      removeAllListeners: unknown;
    };
    socket.readyState = WebSocket.OPEN;
    socket.send = vi.fn();
    socket.close = vi.fn();
    socket.terminate = vi.fn();
    socket.removeAllListeners = vi.fn(() => {
      for (const k of Object.keys(handlers)) delete handlers[k];
    });
    socket.on = vi.fn((event: string, cb: (...args: unknown[]) => void) => {
      handlers[event] = cb;
    });
  } as unknown as () => WebSocket);
  return handlers;
}

function acknowledgeSession(
  client: XaiRealtimeClient,
  handlers: MockEventHandlers,
): void {
  const socket = asInternals(client).ws;
  if (!socket) throw new Error("Missing fixture socket");
  const sent = JSON.parse(socket.send.mock.calls[0][0]);
  handlers.message?.(
    Buffer.from(
      JSON.stringify({
        type: "session.updated",
        session: { model: "grok-voice-3.0", ...sent.session },
      }),
    ),
  );
}

function createConnectedClient(): {
  client: XaiRealtimeClient;
  mockSend: ReturnType<typeof vi.fn>;
  mockWs: MockSocket;
} {
  const client = new XaiRealtimeClient({
    apiKey: "test-key",
    model: "grok-2-realtime",
    voice: "Sal",
  });

  const mockWs = new WebSocket("wss://fake") as MockSocket;
  mockWs.readyState = WebSocket.OPEN;
  const mockSend = vi.fn();
  mockWs.send = mockSend;

  const internals = asInternals(client);
  internals.ws = mockWs;
  internals.state = "connected";

  return { client, mockSend, mockWs };
}

function integrationReply() {
  const { client, mockSend } = createConnectedClient();
  const emit = (event: object) =>
    asInternals(client).handleMessage(JSON.stringify(event));
  const wire = () => mockSend.mock.calls.map(([json]) => JSON.parse(json));
  let token = "";
  client.enableIntegrationRetirement();
  client.onAudioRequest((id) => {
    token = id;
  });
  client.commitAndRespond();
  emit({ type: "response.created", response: { id: "reply" } });
  emit({
    type: "response.output_audio.delta",
    response_id: "reply",
    item_id: "item",
    content_index: 1,
    delta: Buffer.alloc(9600).toString("base64"),
  });
  return { client, emit, wire, token };
}

describe("Integration playback retirement", () => {
  const checkpoint = { itemId: "item", contentIndex: 1, playedSamples: 2880 };
  const terminal = {
    type: "response.done",
    response: { id: "reply", status: "completed" },
  };
  const ack = {
    type: "conversation.item.truncated",
    item_id: "item",
    content_index: 1,
    audio_end_ms: 120,
  };

  it("keeps the current input transcript through tool continuation", async () => {
    const { client, mockSend } = createConnectedClient();
    const transcript = vi.fn();
    const emit = (event: object) =>
      asInternals(client).handleMessage(JSON.stringify(event));
    client.enableIntegrationRetirement();
    client.onTranscript(transcript);
    client.onFunctionCall(async () => ({
      output: "ok",
      continueResponse: true,
    }));
    try {
      client.commitAndRespond();
      emit({ type: "input_audio_buffer.committed", item_id: "user-1" });
      emit({ type: "response.created", response: { id: "reply-1" } });
      emit({
        type: "response.function_call_arguments.done",
        response_id: "reply-1",
        name: "execute_comm",
        call_id: "call-1",
        arguments: "{}",
      });
      emit({
        type: "response.done",
        response: { id: "reply-1", status: "completed" },
      });
      await vi.waitFor(() =>
        expect(
          mockSend.mock.calls.filter(
            ([data]) => JSON.parse(data).type === "response.create",
          ),
        ).toHaveLength(2),
      );
      emit({
        type: "conversation.item.input_audio_transcription.completed",
        item_id: "user-1",
        transcript: "Continued user turn",
      });
      expect(transcript).toHaveBeenCalledExactlyOnceWith(
        "Continued user turn",
        true,
      );

      emit({ type: "response.created", response: { id: "continued-reply" } });
      emit({
        type: "response.done",
        response: { id: "continued-reply", status: "completed" },
      });
      client.commitAndRespond();
      emit({
        type: "conversation.item.input_audio_transcription.completed",
        item_id: "user-1",
        transcript: "Obsolete transcription",
      });
      expect(transcript).toHaveBeenCalledTimes(1);
    } finally {
      await client.disconnect();
    }
  });

  it("skips cancellation when generation is already terminal", async () => {
    const { client, emit, wire, token } = integrationReply();
    emit(terminal);
    const retired = client.retireIntegrationResponse(token, checkpoint);
    expect(wire()).not.toContainEqual(
      expect.objectContaining({ type: "response.cancel" }),
    );
    expect(wire()).toContainEqual({
      ...ack,
      type: "conversation.item.truncate",
    });
    emit(ack);
    await expect(retired).resolves.toBe(true);
  });

  it("cancels promptly while waiting for the matching terminal checkpoint", async () => {
    const { client, emit, wire, token } = integrationReply();
    let resolve!: (samples: number | null) => void;
    const evidence = new Promise<number | null>((done) => {
      resolve = done;
    });
    const retired = client.retireIntegrationResponse(token, evidence);
    expect(wire()).toContainEqual({
      type: "response.cancel",
      response_id: "reply",
    });
    emit(terminal);
    expect(wire()).not.toContainEqual(
      expect.objectContaining({ type: "conversation.item.truncate" }),
    );
    resolve(2880);
    await vi.waitFor(() =>
      expect(wire()).toContainEqual({
        ...ack,
        type: "conversation.item.truncate",
      }),
    );
    emit(ack);
    await expect(retired).resolves.toBe(true);
  });

  it("ignores deferred evidence after the retirement deadline", async () => {
    vi.useFakeTimers();
    try {
      const { client, emit, wire, token } = integrationReply();
      let resolve!: (samples: number | null) => void;
      const evidence = new Promise<number | null>((done) => {
        resolve = done;
      });
      const retired = client.retireIntegrationResponse(token, evidence);
      emit(terminal);
      await vi.advanceTimersByTimeAsync(3000);
      await expect(retired).resolves.toBe(false);
      resolve(2880);
      await Promise.resolve();
      expect(wire()).not.toContainEqual(
        expect.objectContaining({ type: "conversation.item.truncate" }),
      );
    } finally {
      vi.useRealTimers();
    }
  });

  it("uses the shared known playback count", async () => {
    const { client, emit, wire, token } = integrationReply();
    const retired = client.retireIntegrationResponse(
      token,
      Promise.resolve(playbackCases.known.samples),
    );
    emit(terminal);
    await vi.waitFor(() =>
      expect(wire()).toContainEqual({
        type: "conversation.item.truncate",
        item_id: "item",
        content_index: 1,
        audio_end_ms: playbackCases.known.endMs,
      }),
    );
    emit({ ...ack, audio_end_ms: playbackCases.known.endMs });
    await expect(retired).resolves.toBe(true);
  });

  it("does not truncate unknown playback after active cancellation", async () => {
    const { client, emit, wire, token } = integrationReply();
    const retired = client.retireIntegrationResponse(
      token,
      playbackCases.unknown,
    );
    expect(wire()).toContainEqual({
      type: "response.cancel",
      response_id: "reply",
    });
    emit(terminal);
    await expect(retired).resolves.toBe(false);
    expect(wire()).not.toContainEqual(
      expect.objectContaining({ type: "conversation.item.truncate" }),
    );
  });

  it.each([
    "conversation.item.added",
    "response.output_item.added",
  ])("invalidates old evidence when %s introduces another assistant item", async (type) => {
    const { client, emit, wire, token } = integrationReply();
    emit({
      type,
      response_id: "reply",
      item: { id: "new", type: "message", role: "assistant" },
    });
    const retired = client.retireIntegrationResponse(token, checkpoint);
    emit(terminal);
    await expect(retired).resolves.toBe(false);
    expect(wire()).not.toContainEqual(
      expect.objectContaining({ type: "conversation.item.truncate" }),
    );
  });

  it.each([
    "conversation.item.added",
    "response.output_item.added",
  ])("invalidates an outstanding truncate when %s introduces a new assistant item", async (type) => {
    const { client, emit, wire, token } = integrationReply();
    const retired = client.retireIntegrationResponse(token, checkpoint);
    emit(terminal);
    expect(wire()).toContainEqual({
      ...ack,
      type: "conversation.item.truncate",
    });
    emit({
      type,
      response_id: "reply",
      item: { id: "new", type: "message", role: "assistant" },
    });
    emit(ack);
    await expect(retired).resolves.toBe(false);
  });

  it("keeps duplicate assistant items and ignores non-assistant items", async () => {
    const { client, emit, token } = integrationReply();
    for (const item of [
      { id: "item", type: "message", role: "assistant" },
      { id: "other", type: "message", role: "user" },
      { id: "tool", type: "function_call", role: "assistant" },
    ])
      emit({ type: "conversation.item.added", item });
    const retired = client.retireIntegrationResponse(token, checkpoint);
    emit(terminal);
    emit(ack);
    await expect(retired).resolves.toBe(true);
  });

  it.each([
    ["wrong item", { itemId: "other", contentIndex: 1, playedSamples: 2880 }],
    ["wrong content", { itemId: "item", contentIndex: 0, playedSamples: 2880 }],
    [
      "beyond segment",
      { itemId: "item", contentIndex: 1, playedSamples: 4801 },
    ],
  ])("rejects %s checkpoint", async (_name, value) => {
    const { client, emit, wire, token } = integrationReply();
    const retired = client.retireIntegrationResponse(token, value);
    emit(terminal);
    await expect(retired).resolves.toBe(false);
    expect(wire()).not.toContainEqual(
      expect.objectContaining({ type: "conversation.item.truncate" }),
    );
  });

  it("rejects a stale token without mutating provider history", async () => {
    const { client, wire } = integrationReply();
    await expect(
      client.retireIntegrationResponse("stale", checkpoint),
    ).resolves.toBe(false);
    expect(wire()).not.toContainEqual(
      expect.objectContaining({ type: "response.cancel" }),
    );
  });

  it.each([
    ["other", 1],
    ["item", 2],
  ])("rejects ambiguous audio item %s content %s", async (item_id, content_index) => {
    const { client, emit, wire, token } = integrationReply();
    emit({
      type: "response.output_audio.delta",
      response_id: "reply",
      item_id,
      content_index,
      delta: Buffer.alloc(2).toString("base64"),
    });
    const retired = client.retireIntegrationResponse(token, checkpoint);
    emit(terminal);
    await expect(retired).resolves.toBe(false);
    expect(wire()).not.toContainEqual(
      expect.objectContaining({ type: "conversation.item.truncate" }),
    );
  });

  it("rejects a segment whose sample counter overflows", async () => {
    const { client, emit, wire, token } = integrationReply();
    const response = Reflect.get(client, "integrationResponse") as {
      segment: { samples: number };
    };
    response.segment.samples = Number.MAX_SAFE_INTEGER;
    emit({
      type: "response.output_audio.delta",
      response_id: "reply",
      item_id: "item",
      content_index: 1,
      delta: Buffer.alloc(2).toString("base64"),
    });
    const retired = client.retireIntegrationResponse(token, checkpoint);
    emit(terminal);
    await expect(retired).resolves.toBe(false);
    expect(wire()).not.toContainEqual(
      expect.objectContaining({ type: "conversation.item.truncate" }),
    );
  });

  it("ignores a stale response item event", async () => {
    const { client, emit, token } = integrationReply();
    emit({
      type: "response.output_item.added",
      response_id: "old",
      item: { id: "other", type: "message", role: "assistant" },
    });
    const retired = client.retireIntegrationResponse(token, checkpoint);
    emit(terminal);
    emit(ack);
    await expect(retired).resolves.toBe(true);
  });

  it("holds evidence arriving before generation completion and accepts exactly one matching ack", async () => {
    const { client, emit, wire, token } = integrationReply();
    let resolve!: (samples: number | null) => void;
    const evidence = new Promise<number | null>((done) => {
      resolve = done;
    });
    const retired = client.retireIntegrationResponse(token, evidence);
    resolve(2880);
    await Promise.resolve();
    expect(wire()).not.toContainEqual(
      expect.objectContaining({ type: "conversation.item.truncate" }),
    );
    emit(terminal);
    expect(
      wire().filter((e) => e.type === "conversation.item.truncate"),
    ).toHaveLength(1);
    let settled = false;
    void retired.then(() => {
      settled = true;
    });
    emit({ ...ack, content_index: 0 });
    await Promise.resolve();
    expect(settled).toBe(false);
    emit(ack);
    await expect(retired).resolves.toBe(true);
    emit(ack);
    expect(
      wire().filter((e) => e.type === "conversation.item.truncate"),
    ).toHaveLength(1);
  });

  it("does not extend the deadline for late generation or acknowledgements", async () => {
    vi.useFakeTimers();
    try {
      const { client, emit, wire, token } = integrationReply();
      const retired = client.retireIntegrationResponse(
        token,
        Promise.resolve(2880),
      );
      await Promise.resolve();
      await vi.advanceTimersByTimeAsync(2999);
      emit(terminal);
      emit({ ...ack, content_index: 0 });
      await vi.advanceTimersByTimeAsync(1);
      await expect(retired).resolves.toBe(false);
      emit(terminal);
      emit(ack);
      expect(
        wire().filter((e) => e.type === "conversation.item.truncate"),
      ).toHaveLength(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it("requires a matching terminal and exact playback acknowledgement before the deadline", async () => {
    vi.useFakeTimers();
    try {
      const { client, emit, wire, token } = integrationReply();
      const retired = client.retireIntegrationResponse(token, checkpoint);
      emit({ ...terminal, response: { id: "stale", status: "completed" } });
      emit(ack);
      expect(wire()).not.toContainEqual(
        expect.objectContaining({ type: "conversation.item.truncate" }),
      );
      emit(terminal);
      emit({ ...ack, audio_end_ms: 119 });
      await vi.advanceTimersByTimeAsync(3_000);
      await expect(retired).resolves.toBe(false);
      emit(ack);
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("XaiRealtimeClient", () => {
  describe("session config", () => {
    it("sends xAI-native session.update with audio format", () => {
      const { client, mockSend } = createConnectedClient();

      asInternals(client).sendSessionConfig();

      expect(mockSend).toHaveBeenCalledTimes(1);
      const sent = JSON.parse(mockSend.mock.calls[0][0]);

      expect(sent.type).toBe("session.update");
      expect(sent.session.model).toBeUndefined();
      expect(sent.session.reasoning).toEqual({ effort: "high" });
      expect(sent.session.voice).toBe("Sal");
      expect(sent.session.audio).toEqual({
        input: {
          format: {
            type: "audio/pcm",
            rate: 24000,
          },
        },
        output: {
          format: {
            type: "audio/pcm",
            rate: 24000,
          },
        },
      });
      expect(sent.session.turn_detection).toEqual({ type: null });
      expect(sent.session.tools).toBeDefined();
      expect(Array.isArray(sent.session.tools)).toBe(true);
    });

    it("does NOT send OpenAI-specific fields (modalities, input_audio_format, output_audio_format)", () => {
      const { client, mockSend } = createConnectedClient();

      asInternals(client).sendSessionConfig();

      const sent = JSON.parse(mockSend.mock.calls[0][0]);

      expect(sent.session.modalities).toBeUndefined();
      expect(sent.session.input_audio_format).toBeUndefined();
      expect(sent.session.output_audio_format).toBeUndefined();
    });

    it("uses model + voice overrides when provided", () => {
      const client = new XaiRealtimeClient({
        apiKey: "test-key",
        model: "grok-2-realtime",
        voice: "Ara",
      });

      const mockWs = new WebSocket("wss://fake") as MockSocket;
      mockWs.readyState = WebSocket.OPEN;
      const mockSend = vi.fn();
      mockWs.send = mockSend;

      const internals = asInternals(client);
      internals.ws = mockWs;
      internals.state = "connected";

      internals.sendSessionConfig();

      const sent = JSON.parse(mockSend.mock.calls[0][0]);
      expect(sent.type).toBe("session.update");
      expect(sent.session.model).toBeUndefined();
      expect(sent.session.reasoning).toEqual({ effort: "high" });
      expect(sent.session.voice).toBe("Ara");
    });
  });

  describe("event handlers", () => {
    it("routes response.output_audio.delta to audioCallback", () => {
      const { client } = createConnectedClient();
      client.commitAndRespond();
      asInternals(client).handleMessage(
        JSON.stringify({
          type: "response.created",
          response: { id: "fixture" },
        }),
      );
      const audioCallback = vi.fn();
      client.onAudio(audioCallback);

      asInternals(client).handleMessage(
        JSON.stringify({
          response_id: "fixture",
          type: "response.output_audio.delta",
          delta: "AQIDBA==",
        }),
      );

      expect(audioCallback).toHaveBeenCalledWith(
        "AQIDBA==",
        expect.any(String),
      );
    });

    it("routes response.output_audio.done to audioDoneCallback", () => {
      const { client } = createConnectedClient();
      client.commitAndRespond();
      asInternals(client).handleMessage(
        JSON.stringify({
          type: "response.created",
          response: { id: "fixture" },
        }),
      );
      const audioDoneCallback = vi.fn();
      client.onAudioDone(audioDoneCallback);

      asInternals(client).handleMessage(
        JSON.stringify({
          response_id: "fixture",
          type: "response.output_audio.done",
        }),
      );

      expect(audioDoneCallback).toHaveBeenCalled();
    });

    it("routes response.output_audio_transcript.delta to responseTextCallback", () => {
      const { client } = createConnectedClient();
      client.commitAndRespond();
      asInternals(client).handleMessage(
        JSON.stringify({
          type: "response.created",
          response: { id: "fixture" },
        }),
      );
      const responseTextCallback = vi.fn();
      client.onResponseText(responseTextCallback);

      asInternals(client).handleMessage(
        JSON.stringify({
          response_id: "fixture",
          type: "response.output_audio_transcript.delta",
          delta: "Hello",
        }),
      );

      expect(responseTextCallback).toHaveBeenCalledWith("Hello", false);
    });

    it("routes response.output_audio_transcript.done to responseTextCallback with isFinal", () => {
      const { client } = createConnectedClient();
      client.commitAndRespond();
      asInternals(client).handleMessage(
        JSON.stringify({
          type: "response.created",
          response: { id: "fixture" },
        }),
      );
      const responseTextCallback = vi.fn();
      client.onResponseText(responseTextCallback);

      asInternals(client).handleMessage(
        JSON.stringify({
          response_id: "fixture",
          type: "response.output_audio_transcript.done",
          text: "Hello world",
        }),
      );

      expect(responseTextCallback).toHaveBeenCalledWith("Hello world", true);
    });

    it("handles response.output_audio_transcript.done with undefined text (xAI omits field)", () => {
      const { client } = createConnectedClient();
      client.commitAndRespond();
      asInternals(client).handleMessage(
        JSON.stringify({
          type: "response.created",
          response: { id: "fixture" },
        }),
      );
      const responseTextCallback = vi.fn();
      client.onResponseText(responseTextCallback);

      asInternals(client).handleMessage(
        JSON.stringify({
          response_id: "fixture",
          type: "response.output_audio_transcript.done",
        }),
      );

      expect(responseTextCallback).toHaveBeenCalledWith("", true);
    });

    it("handles conversation.item.input_audio_transcription.completed with undefined transcript", () => {
      const { client } = createConnectedClient();
      const transcriptCallback = vi.fn();
      client.onTranscript(transcriptCallback);

      asInternals(client).handleMessage(
        JSON.stringify({
          type: "conversation.item.input_audio_transcription.completed",
        }),
      );

      expect(transcriptCallback).toHaveBeenCalledWith("", true);
    });

    it("handles conversation.item.input_audio_transcription.completed", () => {
      const { client } = createConnectedClient();
      const transcriptCallback = vi.fn();
      client.onTranscript(transcriptCallback);

      asInternals(client).handleMessage(
        JSON.stringify({
          type: "conversation.item.input_audio_transcription.completed",
          transcript: "Tanker request refuel",
        }),
      );

      expect(transcriptCallback).toHaveBeenCalledWith(
        "Tanker request refuel",
        true,
      );
    });
  });

  describe("updateChannelContext", () => {
    it("sends only instructions in session.update (shallow merge safe)", () => {
      const { client, mockSend } = createConnectedClient();

      client.updateChannelContext({
        channel: "TX1",
        radio_name: "UHF1",
        frequency_mhz: 251.0,
        recipient: "Tower",
        recipient_type: "Radio",
        recipient_category: null,
      });

      expect(mockSend).not.toHaveBeenCalled();
      client.commitAndRespond();
      const sent = JSON.parse(mockSend.mock.calls[0][0]);

      expect(sent.type).toBe("session.update");
      expect(sent.session.instructions).toBeDefined();
      expect(typeof sent.session.instructions).toBe("string");

      expect(sent.session.audio).toBeUndefined();
      expect(sent.session.turn_detection).toBeUndefined();
      expect(sent.session.voice).toBeUndefined();
      expect(sent.session.tools).toBeUndefined();
    });

    it("includes channel context in instructions", () => {
      const { client, mockSend } = createConnectedClient();

      client.updateChannelContext({
        channel: "TX2",
        radio_name: "UHF2",
        frequency_mhz: 251.0,
        recipient: "AWACS",
        recipient_type: "Radio",
        recipient_category: null,
      });
      client.sendText("test turn");

      const sent = JSON.parse(mockSend.mock.calls[0][0]);
      expect(sent.session.instructions).toContain("AWACS");
      expect(sent.session.instructions).toContain("251");
    });

    it("resets to default instructions when channelContext is null", () => {
      const { client, mockSend } = createConnectedClient();

      client.updateChannelContext(null);
      client.sendText("test turn");

      const sent = JSON.parse(mockSend.mock.calls[0][0]);
      expect(sent.session.instructions).toContain(
        "naval aviation voice assistant",
      );
      expect(sent.session.instructions).not.toContain("AWACS");
    });
  });

  describe("audio operations", () => {
    it("retains the queued audio baseline while cache changes and earlier continuations run", async () => {
      const { client, mockSend } = createConnectedClient();
      client.updateChannelContext(null, "first audio baseline");
      client.commitAndRespond();
      asInternals(client).handleMessage(
        JSON.stringify({ type: "response.created", response: { id: "old" } }),
      );
      client.updateChannelContext(null, "queued audio baseline");
      client.commitAndRespond();
      client.updateChannelContext(null, "later cache");
      const updates = () =>
        mockSend.mock.calls
          .map(([text]) => JSON.parse(text))
          .filter((event) => event.type === "session.update");
      expect(updates()).toHaveLength(1);
      asInternals(client).handleMessage(
        JSON.stringify({
          type: "response.done",
          response: { id: "old", status: "completed" },
        }),
      );
      expect(updates()).toHaveLength(2);
      expect(updates()[1].session.instructions).toContain(
        "queued audio baseline",
      );
      expect(updates()[1].session.instructions).not.toContain("later cache");
      await client.disconnect();
    });

    it("sends input_audio_buffer.append with base64 audio", () => {
      const { client, mockSend } = createConnectedClient();

      client.sendAudio("SGVsbG8gd29ybGQ=");

      expect(mockSend).toHaveBeenCalledTimes(1);
      const sent = JSON.parse(mockSend.mock.calls[0][0]);

      expect(sent.type).toBe("input_audio_buffer.append");
      expect(sent.audio).toBe("SGVsbG8gd29ybGQ=");
    });

    it("sends input_audio_buffer.commit", () => {
      const { client, mockSend } = createConnectedClient();

      client.commitAudio();

      expect(mockSend).toHaveBeenCalledTimes(1);
      const sent = JSON.parse(mockSend.mock.calls[0][0]);

      expect(sent.type).toBe("input_audio_buffer.commit");
    });

    it("commitAndRespond sends input_audio_buffer.commit then response.create in order", () => {
      const { client, mockSend } = createConnectedClient();

      client.commitAndRespond();

      expect(mockSend).toHaveBeenCalledTimes(2);

      const commit = JSON.parse(mockSend.mock.calls[0][0]);
      expect(commit.type).toBe("input_audio_buffer.commit");

      const responseCreate = JSON.parse(mockSend.mock.calls[1][0]);
      expect(responseCreate.type).toBe("response.create");
    });
  });

  describe("function calls", () => {
    it("updates discovered read-only tools at the next submitted turn", () => {
      const { client, mockSend } = createConnectedClient();
      const tools = [
        {
          type: "function" as const,
          name: "query_cockpit",
          description: "read",
          parameters: { type: "object" as const, properties: {} },
        },
      ];
      client.updateChannelContext(null, "fresh baseline", tools);
      client.sendText("read");
      const sent = mockSend.mock.calls.map(([s]) => JSON.parse(s));
      expect(
        sent
          .find((e) => e.type === "session.update")
          .session.tools.some(
            (t: { name: string }) => t.name === "query_cockpit",
          ),
      ).toBe(true);
      client.disconnect();
    });
    it("removes prior read-only call and result items before the next turn, retaining discussion", async () => {
      const { client, mockSend } = createConnectedClient();
      client.onFunctionCall(async () => ({
        output: "qualified cockpit observation",
        continueResponse: true,
      }));
      client.commitAndRespond();
      const event = (value: unknown) =>
        asInternals(client).handleMessage(JSON.stringify(value));
      event({ type: "response.created", response: { id: "query-response" } });
      event({
        type: "response.function_call_arguments.done",
        response_id: "query-response",
        item_id: "query-input",
        name: "query_cockpit",
        call_id: "query-call",
        arguments: "{}",
      });
      await vi.waitFor(() =>
        expect(
          mockSend.mock.calls.some(
            ([s]) =>
              JSON.parse(s).item?.output === "qualified cockpit observation",
          ),
        ).toBe(true),
      );
      const output = mockSend.mock.calls
        .map(([s]) => JSON.parse(s))
        .find((e) => e.item?.output === "qualified cockpit observation");
      event({
        type: "response.done",
        response: { id: "query-response", status: "completed" },
      });
      event({ type: "response.created", response: { id: "answer" } });
      event({
        type: "response.done",
        response: { id: "answer", status: "completed" },
      });
      mockSend.mockClear();
      client.sendText("fresh question");
      const sent = mockSend.mock.calls.map(([s]) => JSON.parse(s));
      expect(
        sent
          .filter((e) => e.type === "conversation.item.delete")
          .map((e) => e.item_id),
      ).toEqual(["query-input", output.item.id]);
      expect(
        sent.findIndex((e) => e.type === "conversation.item.delete"),
      ).toBeLessThan(sent.findIndex((e) => e.type === "response.create"));
      expect(
        sent.some(
          (e) =>
            e.type === "conversation.item.create" && e.item?.role === "user",
        ),
      ).toBe(true);
      client.disconnect();
    });

    it("handles response.function_call_arguments.done and sends result", async () => {
      const { client, mockSend } = createConnectedClient();
      client.commitAndRespond();
      asInternals(client).handleMessage(
        JSON.stringify({
          type: "response.created",
          response: { id: "fixture" },
        }),
      );
      mockSend.mockClear();
      const functionCallCallback = vi
        .fn()
        .mockResolvedValue("Function executed successfully");
      client.onFunctionCall(functionCallCallback);

      asInternals(client).handleMessage(
        JSON.stringify({
          type: "response.function_call_arguments.done",
          response_id: "fixture",
          name: "execute_comm",
          call_id: "call_123",
          arguments: JSON.stringify({ intent: "COMMS.TANKER_REQUEST_REFUEL" }),
        }),
      );

      await new Promise((resolve) => setTimeout(resolve, 10));

      expect(functionCallCallback).toHaveBeenCalledWith(
        "execute_comm",
        { intent: "COMMS.TANKER_REQUEST_REFUEL" },
        "call_123",
      );

      asInternals(client).handleMessage(
        JSON.stringify({
          type: "response.done",
          response: { id: "fixture", status: "completed" },
        }),
      );
      expect(mockSend).toHaveBeenCalledTimes(2);
      const createItem = JSON.parse(mockSend.mock.calls[0][0]);
      expect(createItem.type).toBe("conversation.item.create");
      expect(createItem.item.type).toBe("function_call_output");
      expect(createItem.item.call_id).toBe("call_123");
      expect(createItem.item.output).toBe("Function executed successfully");

      const responseCreate = JSON.parse(mockSend.mock.calls[1][0]);
      expect(responseCreate.type).toBe("response.create");
    });
  });

  describe("reconnection", () => {
    // Escalation, cap, jitter, and dedup assertions live in
    // reconnect-backoff.test.ts now — this block only asserts site-specific
    // wiring (delegation to the backoff on trigger) and site-specific
    // invariants (teardown through stop/resume).

    it("wiring: on close, backoff.schedule is called with a function callback", async () => {
      const handlers = installMockSocketFactory();
      try {
        const client = new XaiRealtimeClient({
          apiKey: "test-key",
          model: "grok-2-realtime",
          voice: "Sal",
        });
        const connectPromise = client.connect();
        handlers.open?.();
        acknowledgeSession(client, handlers);
        await connectPromise;

        const internals = asInternals(client);
        const scheduleSpy = vi.spyOn(internals.backoff, "schedule");
        handlers.close?.(1006, Buffer.from("abnormal"));

        // Assert the call shape, not just that it was called. Guards
        // against a refactor that passes `undefined` or `null` through
        // the wiring and would otherwise pass a toHaveBeenCalled check.
        expect(scheduleSpy).toHaveBeenCalledWith(expect.any(Function));
        await client.disconnect();
      } finally {
        vi.mocked(WebSocket).mockReset();
      }
    });

    it("disconnect suppresses reconnection", async () => {
      vi.useFakeTimers();
      try {
        const { client } = createConnectedClient();
        const internals = asInternals(client);

        internals.backoff.resume();
        internals.scheduleReconnectRetry();
        expect(hasPendingReconnectTimer(internals.backoff)).toBe(true);

        await client.disconnect();

        expect(internals.backoff.active).toBe(false);
        expect(hasPendingReconnectTimer(internals.backoff)).toBe(false);
        expect(internals.backoff.currentDelay).toBe(3000);
      } finally {
        vi.useRealTimers();
      }
    });

    it("connect after disconnect re-enables reconnect", async () => {
      const eventHandlers: Record<string, (...args: unknown[]) => void> = {};
      vi.mocked(WebSocket).mockImplementationOnce(function (this: WebSocket) {
        const socket = this as unknown as {
          readyState: number;
          send: unknown;
          close: unknown;
          on: unknown;
          removeAllListeners: unknown;
        };
        socket.readyState = WebSocket.OPEN;
        socket.send = vi.fn();
        socket.close = vi.fn();
        socket.removeAllListeners = vi.fn();
        socket.on = vi.fn((event: string, cb: (...args: unknown[]) => void) => {
          eventHandlers[event] = cb;
        });
      } as unknown as () => WebSocket);

      const client = new XaiRealtimeClient({
        apiKey: "test-key",
        model: "grok-2-realtime",
        voice: "Sal",
      });

      const connectPromise = client.connect();
      eventHandlers.open();
      acknowledgeSession(client, eventHandlers);
      await connectPromise;

      const internals = asInternals(client);
      expect(internals.backoff.active).toBe(true);

      await client.disconnect();
    });

    it("onConnectionChanged does not fire on initial connect", async () => {
      const eventHandlers: Record<string, (...args: unknown[]) => void> = {};
      vi.mocked(WebSocket).mockImplementationOnce(function (this: WebSocket) {
        const socket = this as unknown as {
          readyState: number;
          send: unknown;
          close: unknown;
          on: unknown;
          removeAllListeners: unknown;
        };
        socket.readyState = WebSocket.OPEN;
        socket.send = vi.fn();
        socket.close = vi.fn();
        socket.removeAllListeners = vi.fn();
        socket.on = vi.fn((event: string, cb: (...args: unknown[]) => void) => {
          eventHandlers[event] = cb;
        });
      } as unknown as () => WebSocket);

      const client = new XaiRealtimeClient({
        apiKey: "test-key",
        model: "grok-2-realtime",
        voice: "Sal",
      });

      const connectionCb = vi.fn();
      client.onConnectionChanged(connectionCb);

      const connectPromise = client.connect();
      eventHandlers.open();
      acknowledgeSession(client, eventHandlers);
      await connectPromise;

      expect(connectionCb).not.toHaveBeenCalled();

      await client.disconnect();
    });

    it("onConnectionChanged fires true on reconnect", async () => {
      vi.useFakeTimers();
      try {
        const eventHandlers: Record<string, (...args: unknown[]) => void> = {};
        vi.mocked(WebSocket).mockImplementation(function (this: WebSocket) {
          const socket = this as unknown as {
            readyState: number;
            send: unknown;
            close: unknown;
            on: unknown;
            removeAllListeners: unknown;
          };
          socket.readyState = WebSocket.OPEN;
          socket.send = vi.fn();
          socket.close = vi.fn();
          socket.removeAllListeners = vi.fn();
          socket.on = vi.fn(
            (event: string, cb: (...args: unknown[]) => void) => {
              eventHandlers[event] = cb;
            },
          );
        } as unknown as () => WebSocket);

        const client = new XaiRealtimeClient({
          apiKey: "test-key",
          model: "grok-2-realtime",
          voice: "Sal",
        });

        const connectionCb = vi.fn();
        client.onConnectionChanged(connectionCb);

        // Initial connect — callback should NOT fire
        const connectPromise = client.connect();
        eventHandlers.open();
        acknowledgeSession(client, eventHandlers);
        await connectPromise;
        expect(connectionCb).not.toHaveBeenCalled();

        // Simulate close — triggers scheduleReconnectRetry
        eventHandlers.close(1006, Buffer.from("closed"));
        expect(connectionCb).toHaveBeenCalledWith(false);

        // Advance timer to max jittered delay (3000 * 1.5 = 4500) to trigger reconnect
        connectionCb.mockClear();
        vi.advanceTimersByTime(4500);
        // Reconnect's connect() creates a new WS — fire its open
        eventHandlers.open();
        acknowledgeSession(client, eventHandlers);
        // Let the microtask (promise .then) run
        await vi.advanceTimersByTimeAsync(0);

        expect(connectionCb).toHaveBeenCalledWith(true);

        await client.disconnect();
      } finally {
        vi.useRealTimers();
      }
    });

    it("onConnectionChanged fires false on close", async () => {
      vi.useFakeTimers();
      try {
        const eventHandlers: Record<string, (...args: unknown[]) => void> = {};
        vi.mocked(WebSocket).mockImplementationOnce(function (this: WebSocket) {
          const socket = this as unknown as {
            readyState: number;
            send: unknown;
            close: unknown;
            on: unknown;
            removeAllListeners: unknown;
          };
          socket.readyState = WebSocket.OPEN;
          socket.send = vi.fn();
          socket.close = vi.fn();
          socket.removeAllListeners = vi.fn();
          socket.on = vi.fn(
            (event: string, cb: (...args: unknown[]) => void) => {
              eventHandlers[event] = cb;
            },
          );
        } as unknown as () => WebSocket);

        const client = new XaiRealtimeClient({
          apiKey: "test-key",
          model: "grok-2-realtime",
          voice: "Sal",
        });

        const connectionCb = vi.fn();
        client.onConnectionChanged(connectionCb);

        const connectPromise = client.connect();
        eventHandlers.open();
        acknowledgeSession(client, eventHandlers);
        await connectPromise;

        connectionCb.mockClear();
        eventHandlers.close(1006, Buffer.from("closed"));

        expect(connectionCb).toHaveBeenCalledWith(false);

        await client.disconnect();
      } finally {
        vi.useRealTimers();
      }
    });

    it("open handler resets response state", async () => {
      const eventHandlers: Record<string, (...args: unknown[]) => void> = {};
      vi.mocked(WebSocket).mockImplementationOnce(function (this: WebSocket) {
        const socket = this as unknown as {
          readyState: number;
          send: unknown;
          close: unknown;
          on: unknown;
          removeAllListeners: unknown;
        };
        socket.readyState = WebSocket.OPEN;
        socket.send = vi.fn();
        socket.close = vi.fn();
        socket.removeAllListeners = vi.fn();
        socket.on = vi.fn((event: string, cb: (...args: unknown[]) => void) => {
          eventHandlers[event] = cb;
        });
      } as unknown as () => WebSocket);

      const client = new XaiRealtimeClient({
        apiKey: "test-key",
        model: "grok-2-realtime",
        voice: "Sal",
      });

      const internals = asInternals(client);
      internals.isResponding = true;
      internals.pendingCommit = true;

      const connectPromise = client.connect();
      eventHandlers.open();
      acknowledgeSession(client, eventHandlers);
      await connectPromise;

      expect(internals.isResponding).toBe(false);
      expect(internals.pendingCommit).toBe(false);

      await client.disconnect();
    });

    it("send drops messages when ws is null", () => {
      const { client } = createConnectedClient();
      const internals = asInternals(client);
      internals.ws = null;

      // Should not throw
      client.sendAudio("test");
    });

    it("send drops messages when ws is closed", () => {
      const { client, mockSend, mockWs } = createConnectedClient();
      mockWs.readyState = WebSocket.CLOSED;

      client.sendAudio("test");

      expect(mockSend).not.toHaveBeenCalled();
    });
  });

  describe("fatal error classification", () => {
    function makeClient(): XaiRealtimeClient {
      return new XaiRealtimeClient({
        apiKey: "test-key",
        model: "grok-2-realtime",
        voice: "Sal",
      });
    }

    function fireUnexpectedResponse(
      handlers: MockEventHandlers,
      status: number,
    ): void {
      const res = { statusCode: status, resume: vi.fn() };
      handlers["unexpected-response"]?.({}, res);
    }

    it("unexpected-response 400 marks fatal (xAI returns 400 for invalid bearer tokens)", async () => {
      const handlers = installMockSocketFactory();
      try {
        const client = makeClient();
        const connectionCb = vi.fn();
        client.onConnectionChanged(connectionCb);

        const connectPromise = client.connect();
        fireUnexpectedResponse(handlers, 400);

        await expect(connectPromise).rejects.toThrow(/400/);

        const internals = asInternals(client);
        expect(internals.backoff.active).toBe(false);
        expect(hasPendingReconnectTimer(internals.backoff)).toBe(false);
        expect(client.getStatus().fatal).toBe(true);
        expect(client.getStatus().error).toMatch(/400/);
        expect(client.getStatus().state).toBe("error");
        expect(connectionCb).toHaveBeenCalledTimes(1);
        expect(connectionCb).toHaveBeenCalledWith(false);
      } finally {
        vi.mocked(WebSocket).mockReset();
      }
    });

    it("unexpected-response 401 marks fatal, no reconnect, callback fires once, promise rejects", async () => {
      const handlers = installMockSocketFactory();
      try {
        const client = makeClient();
        const connectionCb = vi.fn();
        client.onConnectionChanged(connectionCb);

        const connectPromise = client.connect();
        fireUnexpectedResponse(handlers, 401);

        await expect(connectPromise).rejects.toThrow(/401/);

        const internals = asInternals(client);
        expect(internals.backoff.active).toBe(false);
        expect(hasPendingReconnectTimer(internals.backoff)).toBe(false);
        expect(client.getStatus().fatal).toBe(true);
        expect(client.getStatus().error).toMatch(/401/);
        // Regression guard: fatal state must survive the handshake teardown.
        expect(client.getStatus().state).toBe("error");
        expect(connectionCb).toHaveBeenCalledTimes(1);
        expect(connectionCb).toHaveBeenCalledWith(false);
      } finally {
        vi.mocked(WebSocket).mockReset();
      }
    });

    it("unexpected-response 403 marks fatal", async () => {
      const handlers = installMockSocketFactory();
      try {
        const client = makeClient();
        const connectPromise = client.connect();
        fireUnexpectedResponse(handlers, 403);
        await expect(connectPromise).rejects.toThrow(/403/);

        const internals = asInternals(client);
        expect(internals.backoff.active).toBe(false);
        expect(client.getStatus().fatal).toBe(true);
      } finally {
        vi.mocked(WebSocket).mockReset();
      }
    });

    it("unexpected-response 410 marks fatal", async () => {
      const handlers = installMockSocketFactory();
      try {
        const client = makeClient();
        const connectPromise = client.connect();
        fireUnexpectedResponse(handlers, 410);
        await expect(connectPromise).rejects.toThrow(/410/);

        const internals = asInternals(client);
        expect(internals.backoff.active).toBe(false);
        expect(client.getStatus().fatal).toBe(true);
      } finally {
        vi.mocked(WebSocket).mockReset();
      }
    });

    it("unexpected-response 404 schedules reconnect (transient) and notifies pilot", async () => {
      vi.useFakeTimers();
      const handlers = installMockSocketFactory();
      try {
        const client = makeClient();
        const connectionCb = vi.fn();
        client.onConnectionChanged(connectionCb);

        const connectPromise = client.connect();
        fireUnexpectedResponse(handlers, 404);
        await expect(connectPromise).rejects.toThrow(/404/);

        const internals = asInternals(client);
        expect(internals.backoff.active).toBe(true);
        expect(client.getStatus().fatal).toBe(false);
        expect(hasPendingReconnectTimer(internals.backoff)).toBe(true);
        // Regression guard: transient handshake failures must fire
        // connectionCallback(false) to match the close handler's behavior,
        // otherwise pilots hear "restored" without a preceding "lost".
        expect(connectionCb).toHaveBeenCalledTimes(1);
        expect(connectionCb).toHaveBeenCalledWith(false);

        await client.disconnect();
      } finally {
        vi.mocked(WebSocket).mockReset();
        vi.useRealTimers();
      }
    });

    it("unexpected-response 429 schedules reconnect (transient)", async () => {
      vi.useFakeTimers();
      const handlers = installMockSocketFactory();
      try {
        const client = makeClient();
        const connectPromise = client.connect();
        fireUnexpectedResponse(handlers, 429);
        await expect(connectPromise).rejects.toThrow(/429/);

        const internals = asInternals(client);
        expect(internals.backoff.active).toBe(true);
        expect(client.getStatus().fatal).toBe(false);
        expect(hasPendingReconnectTimer(internals.backoff)).toBe(true);

        await client.disconnect();
      } finally {
        vi.mocked(WebSocket).mockReset();
        vi.useRealTimers();
      }
    });

    it("close code 1002 marks fatal, callback fires once", async () => {
      const handlers = installMockSocketFactory();
      try {
        const client = makeClient();
        const connectionCb = vi.fn();
        client.onConnectionChanged(connectionCb);

        const connectPromise = client.connect();
        handlers.open?.();
        acknowledgeSession(client, handlers);
        await connectPromise;

        connectionCb.mockClear();
        handlers.close?.(1002, Buffer.from("protocol error"));

        const internals = asInternals(client);
        expect(internals.backoff.active).toBe(false);
        expect(client.getStatus().fatal).toBe(true);
        expect(connectionCb).toHaveBeenCalledTimes(1);
        expect(connectionCb).toHaveBeenCalledWith(false);
      } finally {
        vi.mocked(WebSocket).mockReset();
      }
    });

    it("close code 1008 schedules reconnect (transient regression guard)", async () => {
      vi.useFakeTimers();
      const handlers = installMockSocketFactory();
      try {
        const client = makeClient();
        const connectPromise = client.connect();
        handlers.open?.();
        acknowledgeSession(client, handlers);
        await connectPromise;

        handlers.close?.(1008, Buffer.from("policy"));

        const internals = asInternals(client);
        expect(internals.backoff.active).toBe(true);
        expect(client.getStatus().fatal).toBe(false);
        expect(hasPendingReconnectTimer(internals.backoff)).toBe(true);

        await client.disconnect();
      } finally {
        vi.mocked(WebSocket).mockReset();
        vi.useRealTimers();
      }
    });

    it("close code 1006 schedules reconnect (existing behavior)", async () => {
      vi.useFakeTimers();
      const handlers = installMockSocketFactory();
      try {
        const client = makeClient();
        const connectPromise = client.connect();
        handlers.open?.();
        acknowledgeSession(client, handlers);
        await connectPromise;

        handlers.close?.(1006, Buffer.from("abnormal"));

        const internals = asInternals(client);
        expect(internals.backoff.active).toBe(true);
        expect(client.getStatus().fatal).toBe(false);
        expect(hasPendingReconnectTimer(internals.backoff)).toBe(true);

        await client.disconnect();
      } finally {
        vi.mocked(WebSocket).mockReset();
        vi.useRealTimers();
      }
    });

    it("close code 4001 schedules reconnect (regression guard — now transient)", async () => {
      vi.useFakeTimers();
      const handlers = installMockSocketFactory();
      try {
        const client = makeClient();
        const connectPromise = client.connect();
        handlers.open?.();
        acknowledgeSession(client, handlers);
        await connectPromise;

        handlers.close?.(4001, Buffer.from("app code"));

        const internals = asInternals(client);
        expect(internals.backoff.active).toBe(true);
        expect(client.getStatus().fatal).toBe(false);
        expect(hasPendingReconnectTimer(internals.backoff)).toBe(true);

        await client.disconnect();
      } finally {
        vi.mocked(WebSocket).mockReset();
        vi.useRealTimers();
      }
    });

    it("error event with 'Unexpected server response: 401' triggers fatal via defensive fallback", async () => {
      const handlers = installMockSocketFactory();
      try {
        const client = makeClient();
        const connectPromise = client.connect();
        const err = new Error("Unexpected server response: 401");
        handlers.error?.(err);

        await expect(connectPromise).rejects.toThrow(
          /Unexpected server response: 401/,
        );

        const internals = asInternals(client);
        expect(internals.backoff.active).toBe(false);
        expect(client.getStatus().fatal).toBe(true);
        expect(client.getStatus().error).toMatch(/401/);
      } finally {
        vi.mocked(WebSocket).mockReset();
      }
    });

    it("connect() after fatal resets fatal flag, latch, and re-enables backoff", async () => {
      const handlers = installMockSocketFactory();
      try {
        const client = makeClient();
        const connectPromise = client.connect();
        fireUnexpectedResponse(handlers, 401);
        await expect(connectPromise).rejects.toThrow();

        let internals = asInternals(client);
        expect(client.getStatus().fatal).toBe(true);
        expect(internals.backoff.active).toBe(false);
        expect(internals.lastErrorFatal).toBe(true);

        // Manual recovery — call connect() again. Open the new socket so the promise resolves.
        const reconnectPromise = client.connect();
        handlers.open?.();
        acknowledgeSession(client, handlers);
        await reconnectPromise;

        internals = asInternals(client);
        expect(client.getStatus().fatal).toBe(false);
        expect(client.getStatus().error).toBeNull();
        expect(internals.backoff.active).toBe(true);
        expect(internals.lastErrorFatal).toBe(false);
        expect(internals.backoff.currentDelay).toBe(3000);

        await client.disconnect();
      } finally {
        vi.mocked(WebSocket).mockReset();
      }
    });

    it("fatal close clears a pending reconnect timer", async () => {
      vi.useFakeTimers();
      const handlers = installMockSocketFactory();
      try {
        const client = makeClient();
        const connectPromise = client.connect();
        handlers.open?.();
        acknowledgeSession(client, handlers);
        await connectPromise;

        const internals = asInternals(client);
        internals.backoff.resume();
        internals.scheduleReconnectRetry();
        expect(hasPendingReconnectTimer(internals.backoff)).toBe(true);

        handlers.close?.(1002, Buffer.from("protocol"));

        expect(hasPendingReconnectTimer(internals.backoff)).toBe(false);
        expect(internals.backoff.active).toBe(false);
        expect(client.getStatus().fatal).toBe(true);
      } finally {
        vi.mocked(WebSocket).mockReset();
        vi.useRealTimers();
      }
    });

    it("connectionCallback fires exactly once on fatal close (latch suppresses double-fire)", async () => {
      const handlers = installMockSocketFactory();
      try {
        const client = makeClient();
        const connectionCb = vi.fn();
        client.onConnectionChanged(connectionCb);

        const connectPromise = client.connect();
        handlers.open?.();
        acknowledgeSession(client, handlers);
        await connectPromise;

        connectionCb.mockClear();
        handlers.close?.(1003, Buffer.from("unsupported"));

        expect(connectionCb).toHaveBeenCalledTimes(1);
        expect(connectionCb).toHaveBeenCalledWith(false);
      } finally {
        vi.mocked(WebSocket).mockReset();
      }
    });

    it("connect() promise rejects (not pends) on fatal unexpected-response", async () => {
      const handlers = installMockSocketFactory();
      try {
        const client = makeClient();
        const connectPromise = client.connect();
        fireUnexpectedResponse(handlers, 401);

        // Critical: rio/src/index.ts chains .catch() — promise must settle.
        const result = await connectPromise.then(
          () => "resolved",
          (err: Error) => `rejected:${err.message}`,
        );
        expect(result).toMatch(/^rejected:/);
        expect(result).toMatch(/401/);
      } finally {
        vi.mocked(WebSocket).mockReset();
      }
    });

    it("disconnect() clears fatal state so the client is cleanly reusable", async () => {
      const handlers = installMockSocketFactory();
      try {
        const client = makeClient();
        const connectPromise = client.connect();
        handlers.open?.();
        acknowledgeSession(client, handlers);
        await connectPromise;

        handlers.close?.(1002, Buffer.from("protocol"));

        let internals = asInternals(client);
        expect(client.getStatus().fatal).toBe(true);
        expect(client.getStatus().error).toMatch(/1002/);
        expect(internals.lastErrorFatal).toBe(true);
        expect(internals.backoff.active).toBe(false);

        await client.disconnect();

        internals = asInternals(client);
        expect(client.getStatus().fatal).toBe(false);
        // Regression guard: disconnect() must clear lastError too, otherwise
        // getStatus() reports { fatal: false, state: "idle", error: <stale> }
        // which is internally inconsistent for UI/telemetry consumers.
        expect(client.getStatus().error).toBeNull();
        expect(client.getStatus().state).toBe("idle");
        expect(internals.lastErrorFatal).toBe(false);
        expect(internals.backoff.active).toBe(false);
      } finally {
        vi.mocked(WebSocket).mockReset();
      }
    });

    it("connect() preserves backoff.currentDelay so exponential backoff survives retry cycles", async () => {
      vi.useFakeTimers();
      // Math.random = 0.5 → addJitter(delay, 0.5) === delay, so the scheduled
      // setTimeout arg equals the stored delay exactly. This lets us advance
      // the fake timer by the precise pre-escalation delay after each
      // schedule call.
      const randSpy = vi.spyOn(Math, "random").mockReturnValue(0.5);
      const handlers = installMockSocketFactory();
      try {
        const client = makeClient();
        const internals = asInternals(client);

        // Seed the backoff into a mid-retry state with accumulated delay.
        // Pump two schedule-then-fire cycles (3000 → 4500 → 6750) instead of
        // writing `reconnectDelay = 6750` directly — reaching into private
        // state has no test-only production backdoor, and this exercises the
        // real escalation path.
        internals.backoff.resume();
        internals.backoff.schedule(() => {});
        vi.advanceTimersByTime(3000); // fire, delay escalated to 4500
        internals.backoff.schedule(() => {});
        vi.advanceTimersByTime(4500); // fire, delay escalated to 6750
        expect(internals.backoff.currentDelay).toBe(6750);

        const connectPromise = client.connect();
        handlers.open?.();
        acknowledgeSession(client, handlers);
        await connectPromise;

        // Regression invariant: a caller-driven connect() must NOT reset the
        // stored delay. Only markStable (via scheduleReconnectRetry success),
        // stop() (via disconnect or markFatal), or a full teardown may reset
        // it. Collapsing it here would defeat exponential backoff entirely
        // when scheduleReconnectRetry's inner connect() rejects and loops.
        expect(internals.backoff.currentDelay).toBe(6750);

        await client.disconnect();
      } finally {
        vi.mocked(WebSocket).mockReset();
        randSpy.mockRestore();
        vi.useRealTimers();
      }
    });

    it("two rapid fatal events do not double-fire connectionCallback (latch is sticky)", async () => {
      const handlers = installMockSocketFactory();
      try {
        const client = makeClient();
        const connectionCb = vi.fn();
        client.onConnectionChanged(connectionCb);

        const connectPromise = client.connect();
        handlers.open?.();
        acknowledgeSession(client, handlers);
        await connectPromise;

        connectionCb.mockClear();

        // Two fatal close events in quick succession. The close handler does not
        // null out the ws ref, so a stray second close (e.g., from a racing
        // WebSocket internal cleanup) would re-enter the same path. The close
        // handler's lastErrorFatal early-return plus markFatal's idempotency
        // guard must suppress the second connectionCallback invocation.
        handlers.close?.(1002, Buffer.from("protocol"));
        handlers.close?.(1002, Buffer.from("protocol"));

        expect(connectionCb).toHaveBeenCalledTimes(1);
        expect(connectionCb).toHaveBeenCalledWith(false);
        expect(client.getStatus().fatal).toBe(true);
      } finally {
        vi.mocked(WebSocket).mockReset();
      }
    });

    it("markFatal() is idempotent — preserves original reason and does not re-mutate state", async () => {
      const handlers = installMockSocketFactory();
      try {
        const client = makeClient();
        const connectPromise = client.connect();
        handlers.open?.();
        acknowledgeSession(client, handlers);
        await connectPromise;

        // First fatal: 1002 protocol error.
        handlers.close?.(1002, Buffer.from("protocol"));
        expect(client.getStatus().error).toMatch(/1002/);
        const firstReason = client.getStatus().error;

        // A racing second fatal close with a DIFFERENT code. The original
        // reason must win — overwriting it would lose the primary failure
        // cause and confuse operator debugging.
        handlers.close?.(1003, Buffer.from("unsupported"));
        expect(client.getStatus().error).toBe(firstReason);
        expect(client.getStatus().error).not.toMatch(/1003/);
        expect(client.getStatus().fatal).toBe(true);
        // The second close handler sets state="idle" before delegating to
        // markFatal. markFatal's idempotency guard early-returns, so state
        // would stay "idle" if not for the close handler respecting the
        // prior fatal. This assertion catches a regression where a later
        // close clobbers the fatal state="error".
        expect(client.getStatus().state).toBe("error");
      } finally {
        vi.mocked(WebSocket).mockReset();
      }
    });
  });

  describe("reconnect stability gate (#87)", () => {
    function makeClient(): XaiRealtimeClient {
      return new XaiRealtimeClient({
        apiKey: "test-key",
        model: "grok-2-realtime",
        voice: "Sal",
      });
    }

    /**
     * Drive the client through one close → scheduled reconnect → open cycle
     * so `scheduleReconnectRetry`'s success branch runs `markStable()`. Uses
     * the `installMockSocketFactory` handler map so the same handlers object
     * is re-bound for the new WebSocket (the factory mutates `handlers` on
     * every `new WebSocket(...)` call).
     */
    async function driveReconnectSuccess(
      client: XaiRealtimeClient,
      handlers: MockEventHandlers,
      preFirstOpenMs: number,
      reconnectDelayMs: number,
    ): Promise<void> {
      // First `connect()` resolves via an initial open. Advance past the
      // stability window so the initial markStable (from the close→retry
      // path) isn't a factor here — the test only cares about the post-
      // reconnect stability gate, not the initial one.
      const connectPromise = client.connect();
      handlers.open?.();
      acknowledgeSession(client, handlers);
      await connectPromise;

      // Close → close handler arms `scheduleReconnectRetry` via the backoff.
      // Use `preFirstOpenMs` only to advance past any pre-existing stability
      // timer before the close (not relevant on fresh connect but makes the
      // helper composable).
      if (preFirstOpenMs > 0) {
        vi.advanceTimersByTime(preFirstOpenMs);
      }
      handlers.close?.(1006, Buffer.from("closed"));

      // Fire the scheduled reconnect: it calls `connect()` which re-binds
      // the handler map, then we simulate the reconnect-open that triggers
      // `backoff.markStable()` via the .then() chain.
      vi.advanceTimersByTime(reconnectDelayMs);
      handlers.open?.();
      acknowledgeSession(client, handlers);
      // Let the promise .then chain (markStable + connectionCallback) run.
      await vi.advanceTimersByTimeAsync(0);
    }

    it("successful reconnect does NOT reset delay until the stability window has passed", async () => {
      vi.useFakeTimers();
      const randSpy = vi.spyOn(Math, "random").mockReturnValue(0.5);
      const handlers = installMockSocketFactory();
      try {
        const client = makeClient();
        const internals = asInternals(client);

        // Pump the backoff into an escalated state BEFORE the reconnect
        // cycle so the gate has something to defer. Two real
        // schedule-and-fire pumps: 3000 → 4500 → 6750.
        internals.backoff.resume();
        internals.backoff.schedule(() => {});
        vi.advanceTimersByTime(3000);
        internals.backoff.schedule(() => {});
        vi.advanceTimersByTime(4500);
        expect(internals.backoff.currentDelay).toBe(6750);

        // Drive a full close → scheduled reconnect → open cycle. The .then
        // chain inside scheduleReconnectRetry fires `markStable()` which
        // under `stabilityMs: 10_000` arms a stability timer INSTEAD OF
        // resetting currentDelay synchronously.
        await driveReconnectSuccess(client, handlers, 0, 6750);

        // Immediately after the reconnect: delay must still be escalated.
        // The schedule() call inside the close handler bumped it further
        // (6750 → 10125), but the key invariant is that it is NOT base.
        expect(internals.backoff.currentDelay).not.toBe(3000);

        // Advance to just before the stability window expires: still not
        // reset.
        vi.advanceTimersByTime(9_999);
        expect(internals.backoff.currentDelay).not.toBe(3000);

        // Cross the 10s boundary: stability timer fires and collapses to
        // base.
        vi.advanceTimersByTime(1);
        expect(internals.backoff.currentDelay).toBe(3000);

        await client.disconnect();
      } finally {
        vi.mocked(WebSocket).mockReset();
        randSpy.mockRestore();
        vi.useRealTimers();
      }
    });

    it("mid-window disconnect preserves the escalated delay (does not collapse to base)", async () => {
      vi.useFakeTimers();
      const randSpy = vi.spyOn(Math, "random").mockReturnValue(0.5);
      const handlers = installMockSocketFactory();
      try {
        const client = makeClient();
        const internals = asInternals(client);

        // Seed escalated delay.
        internals.backoff.resume();
        internals.backoff.schedule(() => {});
        vi.advanceTimersByTime(3000);
        internals.backoff.schedule(() => {});
        vi.advanceTimersByTime(4500);
        expect(internals.backoff.currentDelay).toBe(6750);

        await driveReconnectSuccess(client, handlers, 0, 6750);
        const delayAfterReconnect = internals.backoff.currentDelay;

        // Advance halfway through the stability window — the gate has NOT
        // fired yet.
        vi.advanceTimersByTime(5_000);
        expect(internals.backoff.currentDelay).toBe(delayAfterReconnect);

        // Simulate a drop inside the stability window. The close handler
        // invokes `scheduleReconnectRetry`, which calls `backoff.schedule`.
        // `schedule()` invalidates the pending stability timer so the
        // escalated delay survives.
        handlers.close?.(1006, Buffer.from("flap"));

        // Advance past where the stability timer would have fired. The
        // invariant is: currentDelay did NOT collapse to base. (It may
        // have stepped further from the in-flight schedule call; what we
        // are guarding against is the stability callback firing and
        // resetting to 3000 in the middle of a flap.)
        vi.advanceTimersByTime(10_000);
        expect(internals.backoff.currentDelay).not.toBe(3000);

        await client.disconnect();
      } finally {
        vi.mocked(WebSocket).mockReset();
        randSpy.mockRestore();
        vi.useRealTimers();
      }
    });
  });
});

import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  decodeBinaryAudioFrame,
  encodeBinaryAudioFrame,
  MSG_TYPE_AUDIO_CAPTURE,
} from "./binary-audio";

const mockLogger = {
  info: vi.fn(),
  warn: vi.fn(),
  error: vi.fn(),
  debug: vi.fn(),
  fatal: vi.fn(),
};
vi.mock("../logging", () => ({
  createLogger: () => mockLogger,
}));

vi.mock("./bind", () => ({
  resolveBindHost: () => "127.0.0.1",
}));

type MockSocket = {
  on: (event: string, handler: (data: Buffer | string) => void) => void;
  close?: ReturnType<typeof vi.fn>;
};

type MockReq = {
  url: string;
  headers: { host: string };
};

type ConnectionHandler = (socket: MockSocket, req?: MockReq) => void;

const mockState: {
  connectionHandler: ConnectionHandler | null;
  serverOptions: { host?: string; port: number } | null;
} = {
  connectionHandler: null,
  serverOptions: null,
};

const defaultReq: MockReq = { url: "/", headers: { host: "127.0.0.1:8080" } };

vi.mock("ws", () => {
  type MockWebSocketServerInstance = {
    on: (event: string, handler: ConnectionHandler) => void;
  };

  function MockWebSocketServer(
    this: MockWebSocketServerInstance,
    options: { host?: string; port: number },
  ) {
    mockState.serverOptions = options;
    this.on = (event: string, handler: ConnectionHandler): void => {
      if (event === "connection") {
        mockState.connectionHandler = (socket: MockSocket, req?: MockReq) =>
          handler(socket, req);
      }
    };
  }

  return { WebSocketServer: MockWebSocketServer };
});

describe("audio-ws", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockState.connectionHandler = null;
    mockState.serverOptions = null;
    vi.resetModules();
  });

  it("starts server on provided port", async () => {
    const { startAudioServer } = await import("./audio-ws");

    startAudioServer({ port: 8080 });

    expect(mockState.serverOptions).toEqual({ host: "127.0.0.1", port: 8080 });
    expect(mockState.connectionHandler).toBeTypeOf("function");
  });

  it("passes explicit identities and clears stale identity for each implicit input", async () => {
    const { startAudioServer } = await import("./audio-ws");
    const onStart = vi.fn((_channel: unknown, _identity: unknown) => true);
    startAudioServer({ port: 8080, onStart });
    const handlers: Record<string, (data: Buffer | string) => void> = {};
    mockState.connectionHandler?.({
      on: (event, handler) => {
        handlers[event] = handler;
      },
    });
    const start = JSON.stringify({
      type: "ptt_start",
      session_id: 7,
      ptt_start_ms: 100,
    });
    handlers.message(start);
    handlers.message(
      encodeBinaryAudioFrame(
        MSG_TYPE_AUDIO_CAPTURE,
        24000,
        true,
        Buffer.alloc(2),
      ),
    );
    handlers.message(start);
    handlers.message(
      encodeBinaryAudioFrame(
        MSG_TYPE_AUDIO_CAPTURE,
        24000,
        true,
        Buffer.alloc(2),
      ),
    );
    const implicit = JSON.stringify({
      audio_chunk: [1],
      context: null,
      ptt_channel: null,
      timestamp_ms: 101,
      is_last: true,
    });
    handlers.message(implicit);
    handlers.message(implicit);
    expect(onStart.mock.calls.map((call) => call[1])).toEqual([
      { sessionId: 7, pttStartMs: 100 },
      { sessionId: 7, pttStartMs: 100 },
      null,
      null,
    ]);
  });

  // --- Legacy JSON tests (backward compat) ---

  it("logs receipt for audio chunks (legacy JSON)", async () => {
    const { startAudioServer } = await import("./audio-ws");

    startAudioServer({ port: 8080 });

    const messageHandlers: Record<string, (data: Buffer | string) => void> = {};
    const socket = {
      on: (event: string, handler: (data: Buffer | string) => void) => {
        messageHandlers[event] = handler;
      },
    };

    mockState.connectionHandler?.(socket);

    const payload = {
      audio_chunk: [1, 2, 3],
      context: null,
      timestamp_ms: 123,
    };

    messageHandlers.message?.(Buffer.from(JSON.stringify(payload)));

    expect(mockLogger.debug).toHaveBeenCalledWith(
      expect.objectContaining({ samples: 3 }),
      "Received samples",
    );
  });

  it("accepts legacy JSON audio message with is_last: true", async () => {
    const onAudioMock = vi.fn();
    const { startAudioServer } = await import("./audio-ws");

    startAudioServer({ port: 8080, onAudio: onAudioMock });

    const messageHandlers: Record<string, (data: Buffer | string) => void> = {};
    const socket = {
      on: (event: string, handler: (data: Buffer | string) => void) => {
        messageHandlers[event] = handler;
      },
    };

    mockState.connectionHandler?.(socket);

    const payload = {
      audio_chunk: [4, 5, 6],
      context: null,
      ptt_channel: null,
      timestamp_ms: 456,
      is_last: true,
    };

    messageHandlers.message?.(Buffer.from(JSON.stringify(payload)));

    // Legacy JSON path converts audio_chunk to Buffer
    expect(onAudioMock).toHaveBeenCalledTimes(1);
    const [audioArg, channelArg, isLastArg] = onAudioMock.mock.calls[0];
    expect(Buffer.isBuffer(audioArg)).toBe(true);
    expect(channelArg).toBeNull();
    expect(isLastArg).toBe(true);
  });

  it("rejects audio message with invalid is_last type", async () => {
    const onAudioMock = vi.fn();
    const { startAudioServer } = await import("./audio-ws");

    startAudioServer({ port: 8080, onAudio: onAudioMock });

    const messageHandlers: Record<string, (data: Buffer | string) => void> = {};
    const socket = {
      on: (event: string, handler: (data: Buffer | string) => void) => {
        messageHandlers[event] = handler;
      },
    };

    mockState.connectionHandler?.(socket);

    const payload = {
      audio_chunk: [10, 11, 12],
      context: null,
      ptt_channel: null,
      timestamp_ms: 999,
      is_last: "true",
    };

    messageHandlers.message?.(Buffer.from(JSON.stringify(payload)));

    expect(onAudioMock).not.toHaveBeenCalled();
  });

  // --- Binary protocol tests ---

  it("handles ptt_start JSON message with channel context", async () => {
    const onAudioMock = vi.fn();
    const { startAudioServer } = await import("./audio-ws");

    startAudioServer({ port: 8080, onAudio: onAudioMock });

    const messageHandlers: Record<string, (data: Buffer | string) => void> = {};
    const socket = {
      on: (event: string, handler: (data: Buffer | string) => void) => {
        messageHandlers[event] = handler;
      },
    };

    mockState.connectionHandler?.(socket);

    // Send ptt_start as text frame (string)
    const pttStart = JSON.stringify({
      type: "ptt_start",
      ptt_channel: {
        channel: "TX4",
        radio_name: null,
        frequency_mhz: null,
        recipient: null,
        recipient_type: "SystemAgent",
        recipient_category: null,
      },
    });
    messageHandlers.message?.(pttStart);

    // ptt_start is metadata only -- onAudio should NOT be called
    expect(onAudioMock).not.toHaveBeenCalled();
  });

  it("handles binary audio_capture frame", async () => {
    const onAudioMock = vi.fn();
    const { startAudioServer } = await import("./audio-ws");

    startAudioServer({ port: 8080, onAudio: onAudioMock });

    const messageHandlers: Record<string, (data: Buffer | string) => void> = {};
    const socket = {
      on: (event: string, handler: (data: Buffer | string) => void) => {
        messageHandlers[event] = handler;
      },
    };

    mockState.connectionHandler?.(socket);

    // First send ptt_start to set channel context
    const pttStart = JSON.stringify({
      type: "ptt_start",
      ptt_channel: {
        channel: "TX1",
        radio_name: "AN/ARC-159",
        frequency_mhz: 264.0,
        recipient: "Texaco",
        recipient_type: "Radio",
        recipient_category: "Tanker",
      },
    });
    messageHandlers.message?.(pttStart);

    // Then send binary audio frame
    const pcm16Payload = Buffer.from([0x00, 0x80, 0xff, 0x7f]); // i16 min, i16 max
    const binaryFrame = encodeBinaryAudioFrame(
      MSG_TYPE_AUDIO_CAPTURE,
      24000,
      false,
      pcm16Payload,
    );
    messageHandlers.message?.(binaryFrame);

    expect(onAudioMock).toHaveBeenCalledTimes(1);
    const [audioArg, channelArg, isLastArg] = onAudioMock.mock.calls[0];

    // Audio should be a Buffer containing just the PCM16 payload (no header)
    expect(Buffer.isBuffer(audioArg)).toBe(true);
    expect(Buffer.compare(audioArg, pcm16Payload)).toBe(0);

    // Channel should come from the ptt_start message
    expect(channelArg).toEqual({
      channel: "TX1",
      radio_name: "AN/ARC-159",
      frequency_mhz: 264.0,
      recipient: "Texaco",
      recipient_type: "Radio",
      recipient_category: "Tanker",
    });

    expect(isLastArg).toBe(false);
  });

  it("handles is_last binary frame", async () => {
    const onAudioMock = vi.fn();
    const { startAudioServer } = await import("./audio-ws");

    startAudioServer({ port: 8080, onAudio: onAudioMock });

    const messageHandlers: Record<string, (data: Buffer | string) => void> = {};
    const socket = {
      on: (event: string, handler: (data: Buffer | string) => void) => {
        messageHandlers[event] = handler;
      },
    };

    mockState.connectionHandler?.(socket);

    // Send ptt_start
    messageHandlers.message?.(
      JSON.stringify({
        type: "ptt_start",
        ptt_channel: {
          channel: "TX4",
          radio_name: null,
          frequency_mhz: null,
          recipient: null,
          recipient_type: "SystemAgent",
          recipient_category: null,
        },
      }),
    );

    // Send final binary frame (with is_final=true, empty payload)
    const finalFrame = encodeBinaryAudioFrame(
      MSG_TYPE_AUDIO_CAPTURE,
      24000,
      true,
      Buffer.alloc(0),
    );
    messageHandlers.message?.(finalFrame);

    expect(onAudioMock).toHaveBeenCalledTimes(1);
    const [audioArg, channelArg, isLastArg] = onAudioMock.mock.calls[0];

    expect(Buffer.isBuffer(audioArg)).toBe(true);
    expect(audioArg.length).toBe(0);
    expect(channelArg?.recipient_type).toBe("SystemAgent");
    expect(isLastArg).toBe(true);
  });

  it("uses null channel when no ptt_start was sent before binary frame", async () => {
    const onAudioMock = vi.fn();
    const { startAudioServer } = await import("./audio-ws");

    startAudioServer({ port: 8080, onAudio: onAudioMock });

    const messageHandlers: Record<string, (data: Buffer | string) => void> = {};
    const socket = {
      on: (event: string, handler: (data: Buffer | string) => void) => {
        messageHandlers[event] = handler;
      },
    };

    mockState.connectionHandler?.(socket);

    // Send binary frame WITHOUT prior ptt_start
    const pcm16 = Buffer.from([0x10, 0x20]);
    const binaryFrame = encodeBinaryAudioFrame(
      MSG_TYPE_AUDIO_CAPTURE,
      24000,
      false,
      pcm16,
    );
    messageHandlers.message?.(binaryFrame);

    expect(onAudioMock).toHaveBeenCalledTimes(1);
    const [, channelArg] = onAudioMock.mock.calls[0];
    expect(channelArg).toBeNull();
  });

  it("rejects binary frame with invalid header (too short)", async () => {
    const onAudioMock = vi.fn();
    const { startAudioServer } = await import("./audio-ws");

    startAudioServer({ port: 8080, onAudio: onAudioMock });

    const messageHandlers: Record<string, (data: Buffer | string) => void> = {};
    const socket = {
      on: (event: string, handler: (data: Buffer | string) => void) => {
        messageHandlers[event] = handler;
      },
    };

    mockState.connectionHandler?.(socket);

    // Send a too-short binary buffer (< 6 bytes header)
    messageHandlers.message?.(Buffer.from([0x02, 0xc0, 0x5d]));

    expect(onAudioMock).not.toHaveBeenCalled();
  });

  // --- Fallback audio tests ---

  it("fallback_audio sets channel with is_fallback: true and recipient_type: Radio", async () => {
    const onAudioMock = vi.fn();
    const { startAudioServer } = await import("./audio-ws");

    startAudioServer({ port: 8080, onAudio: onAudioMock });

    const messageHandlers: Record<string, (data: Buffer | string) => void> = {};
    const socket = {
      on: (event: string, handler: (data: Buffer | string) => void) => {
        messageHandlers[event] = handler;
      },
    };

    mockState.connectionHandler?.(socket);

    // Send fallback_audio text frame
    const fallbackMsg = JSON.stringify({
      type: "fallback_audio",
      session_id: "test-session-42",
      recipient_class: "Tanker",
    });
    messageHandlers.message?.(fallbackMsg);

    // fallback_audio is metadata only — onAudio should NOT be called
    expect(onAudioMock).not.toHaveBeenCalled();

    // Verify structured log output for fallback path
    expect(mockLogger.info).toHaveBeenCalledWith(
      { session: "test-session-42", class: "Tanker" },
      "Vosk miss, routing to cloud STT",
    );
  });

  it("binary frame after fallback_audio reaches onAudio with is_fallback channel", async () => {
    const onAudioMock = vi.fn();
    const { startAudioServer } = await import("./audio-ws");

    startAudioServer({ port: 8080, onAudio: onAudioMock });

    const messageHandlers: Record<string, (data: Buffer | string) => void> = {};
    const socket = {
      on: (event: string, handler: (data: Buffer | string) => void) => {
        messageHandlers[event] = handler;
      },
    };

    mockState.connectionHandler?.(socket);

    // Send fallback_audio metadata
    messageHandlers.message?.(
      JSON.stringify({
        type: "fallback_audio",
        session_id: "fb-session-1",
        recipient_class: "Carrier",
      }),
    );

    // Send binary audio frame
    const pcm16Payload = Buffer.from([0x00, 0x80, 0xff, 0x7f]);
    const binaryFrame = encodeBinaryAudioFrame(
      MSG_TYPE_AUDIO_CAPTURE,
      24000,
      false,
      pcm16Payload,
    );
    messageHandlers.message?.(binaryFrame);

    expect(onAudioMock).toHaveBeenCalledTimes(1);
    const [, channelArg] = onAudioMock.mock.calls[0];

    expect(channelArg).toEqual({
      channel: "TX1",
      radio_name: null,
      frequency_mhz: null,
      recipient: "Carrier",
      recipient_type: "Radio",
      recipient_category: "Carrier",
      is_fallback: true,
    });
  });

  it("fallback_audio with missing fields does not crash", async () => {
    const onAudioMock = vi.fn();
    const { startAudioServer } = await import("./audio-ws");

    startAudioServer({ port: 8080, onAudio: onAudioMock });

    const messageHandlers: Record<string, (data: Buffer | string) => void> = {};
    const socket = {
      on: (event: string, handler: (data: Buffer | string) => void) => {
        messageHandlers[event] = handler;
      },
    };

    mockState.connectionHandler?.(socket);

    // Send minimal fallback_audio (fields may be undefined/missing)
    messageHandlers.message?.(
      JSON.stringify({
        type: "fallback_audio",
      }),
    );

    // Should not crash, onAudio should not be called
    expect(onAudioMock).not.toHaveBeenCalled();
  });

  it("buildChannelSystemPrompt returns fallback-specific prompt for is_fallback", async () => {
    const { buildChannelSystemPrompt } = await import("./audio-ws");

    const fallbackChannel = {
      channel: "TX1" as const,
      radio_name: null,
      frequency_mhz: null,
      recipient: "Tanker",
      recipient_type: "Radio" as const,
      recipient_category: "Tanker",
      is_fallback: true,
    };

    const prompt = buildChannelSystemPrompt(fallbackChannel);
    expect(prompt).toContain("Local speech recognition");
    expect(prompt).toContain("Tanker");
    expect(prompt).toContain("Station and radio are unknown");
    // Should NOT mention "radio frequency" (ICS-safe)
    expect(prompt).not.toContain("radio frequency");
  });

  it("buildChannelSystemPrompt for is_fallback takes priority over Radio prompt", async () => {
    const { buildChannelSystemPrompt } = await import("./audio-ws");

    const fallbackRadioChannel = {
      channel: "TX1" as const,
      radio_name: "AN/ARC-159",
      frequency_mhz: 264.0,
      recipient: "Texaco",
      recipient_type: "Radio" as const,
      recipient_category: "Tanker",
      is_fallback: true,
    };

    const prompt = buildChannelSystemPrompt(fallbackRadioChannel);
    // Should use fallback prompt, not the Radio prompt
    expect(prompt).toContain("Local speech recognition");
    expect(prompt).not.toContain("Texaco");
    expect(prompt).not.toContain("264");
    expect(prompt).not.toContain("transmitting on TX1");
  });

  it("formatChannelLog returns Fallback recovery for is_fallback", async () => {
    const { formatChannelLog } = await import("./audio-ws");

    const fallbackChannel = {
      channel: "TX1" as const,
      radio_name: null,
      frequency_mhz: null,
      recipient: "AWACS",
      recipient_type: "Radio" as const,
      recipient_category: "AWACS",
      is_fallback: true,
    };

    const log = formatChannelLog(fallbackChannel);
    expect(log).toContain("Fallback recovery");
    expect(log).toContain("AWACS");
  });

  it("session context is set to fallback values after fallback_audio handler", async () => {
    const { startAudioServer, getSessionContext } = await import("./audio-ws");

    startAudioServer({ port: 8080 });

    const messageHandlers: Record<string, (data: Buffer | string) => void> = {};
    const socket = {
      on: (event: string, handler: (data: Buffer | string) => void) => {
        messageHandlers[event] = handler;
      },
    };

    mockState.connectionHandler?.(socket);

    const beforeMs = Date.now();

    messageHandlers.message?.(
      JSON.stringify({
        type: "fallback_audio",
        session_id: "fb-ctx-test",
        recipient_class: "Carrier",
      }),
    );

    const afterMs = Date.now();
    const ctx = getSessionContext();
    expect(ctx.sessionId).toBe("fb-ctx-test");
    expect(ctx.pttStartMs).toBeGreaterThanOrEqual(beforeMs);
    expect(ctx.pttStartMs).toBeLessThanOrEqual(afterMs);
  });

  it("empty sentinel binary frame decodes correctly", () => {
    // 6-byte header-only input (empty payload)
    const sentinel = encodeBinaryAudioFrame(
      MSG_TYPE_AUDIO_CAPTURE,
      24000,
      true,
      Buffer.alloc(0),
    );
    const decoded = decodeBinaryAudioFrame(sentinel);

    expect(decoded).not.toBeNull();
    expect(decoded?.msgType).toBe(MSG_TYPE_AUDIO_CAPTURE);
    expect(decoded?.sampleRate).toBe(24000);
    expect(decoded?.isFinal).toBe(true);
    expect(decoded?.payload.length).toBe(0);
  });

  // --- Auth token tests ---

  it("rejects connection when token required but not provided", async () => {
    const { startAudioServer } = await import("./audio-ws");

    startAudioServer({ port: 8080, token: "test-secret" });

    const messageHandlers: Record<string, (data: Buffer | string) => void> = {};
    const socket = {
      on: (event: string, handler: (data: Buffer | string) => void) => {
        messageHandlers[event] = handler;
      },
      close: vi.fn(),
    };

    const req: MockReq = { url: "/", headers: { host: "127.0.0.1:8080" } };
    mockState.connectionHandler?.(socket, req);

    expect(socket.close).toHaveBeenCalledWith(1008, "Unauthorized");
    expect(messageHandlers.message).toBeUndefined();
  });

  it("rejects connection when wrong token is provided", async () => {
    const { startAudioServer } = await import("./audio-ws");

    startAudioServer({ port: 8080, token: "test-secret" });

    const messageHandlers: Record<string, (data: Buffer | string) => void> = {};
    const socket = {
      on: (event: string, handler: (data: Buffer | string) => void) => {
        messageHandlers[event] = handler;
      },
      close: vi.fn(),
    };

    const req: MockReq = {
      url: "/?token=wrong",
      headers: { host: "127.0.0.1:8080" },
    };
    mockState.connectionHandler?.(socket, req);

    expect(socket.close).toHaveBeenCalledWith(1008, "Unauthorized");
    expect(messageHandlers.message).toBeUndefined();
  });

  it("accepts connection when correct token is provided", async () => {
    const { startAudioServer } = await import("./audio-ws");

    startAudioServer({ port: 8080, token: "test-secret" });

    const messageHandlers: Record<string, (data: Buffer | string) => void> = {};
    const socket = {
      on: (event: string, handler: (data: Buffer | string) => void) => {
        messageHandlers[event] = handler;
      },
      close: vi.fn(),
    };

    const req: MockReq = {
      url: "/?token=test-secret",
      headers: { host: "127.0.0.1:8080" },
    };
    mockState.connectionHandler?.(socket, req);

    expect(socket.close).not.toHaveBeenCalled();
    expect(messageHandlers.message).toBeTypeOf("function");
  });

  it("accepts connection when no token is configured", async () => {
    const { startAudioServer } = await import("./audio-ws");

    startAudioServer({ port: 8080 });

    const messageHandlers: Record<string, (data: Buffer | string) => void> = {};
    const socket = {
      on: (event: string, handler: (data: Buffer | string) => void) => {
        messageHandlers[event] = handler;
      },
      close: vi.fn(),
    };

    mockState.connectionHandler?.(socket, defaultReq);

    expect(socket.close).not.toHaveBeenCalled();
    expect(messageHandlers.message).toBeTypeOf("function");
  });
});

describe("PTT input ownership", () => {
  it("prevents a timed-out socket from affecting a new socket owner", async () => {
    vi.useFakeTimers();
    const { startAudioServer } = await import("./audio-ws");
    const { ConversationSession } = await import("../conversation/session");
    const { DeterministicProvider } = await import(
      "../conversation/deterministic"
    );
    const session = new ConversationSession({ sendToolRequest: vi.fn() });
    await session.replace(new DeterministicProvider(true));
    const onEnd = vi.fn(() => session.cancelInput());
    const onAudio = vi.fn((_bytes, _channel, final) => {
      if (final) session.release();
    });
    startAudioServer({
      port: 8080,
      onEnd,
      onAudio,
      onStart: () => session.press({ channel: null }),
    });
    const attach = () => {
      const handlers: Record<string, (data: Buffer | string) => void> = {};
      mockState.connectionHandler?.({
        on: (event, handler) => {
          handlers[event] = handler;
        },
      });
      return handlers;
    };
    const old = attach();
    const fresh = attach();
    try {
      old.message(JSON.stringify({ type: "ptt_start", session_id: 1 }));
      await vi.advanceTimersByTimeAsync(20_000);
      expect(session.isPressed()).toBe(false);
      fresh.message(JSON.stringify({ type: "ptt_start", session_id: 2 }));
      expect(session.isPressed()).toBe(true);
      old.message(
        encodeBinaryAudioFrame(
          MSG_TYPE_AUDIO_CAPTURE,
          24000,
          true,
          Buffer.alloc(2),
        ),
      );
      old.message(JSON.stringify({ type: "ptt_start", session_id: 3 }));
      old.close("");
      expect(onAudio).not.toHaveBeenCalled();
      expect(onEnd).not.toHaveBeenCalled();
      expect(session.isPressed()).toBe(true);
      fresh.message(
        encodeBinaryAudioFrame(
          MSG_TYPE_AUDIO_CAPTURE,
          24000,
          false,
          Buffer.alloc(2),
        ),
      );
      expect(onAudio).toHaveBeenCalledTimes(1);
      fresh.close("");
      expect(onEnd).toHaveBeenCalledTimes(1);
      expect(session.isPressed()).toBe(false);
    } finally {
      await session.close();
      vi.useRealTimers();
    }
  });

  it.each([
    true,
    false,
  ])("releases the prior owner before replacement (accepted=%s)", async (acceptReplacement) => {
    const { startAudioServer } = await import("./audio-ws");
    const { ConversationSession } = await import("../conversation/session");
    const { DeterministicProvider } = await import(
      "../conversation/deterministic"
    );
    const session = new ConversationSession({ sendToolRequest: vi.fn() });
    await session.replace(new DeterministicProvider(true));
    const onEnd = vi.fn(() => session.cancelInput());
    const onAudio = vi.fn((_bytes, _channel, final) => {
      if (final) session.release();
    });
    let starts = 0;
    const onStart = vi.fn(() => {
      starts++;
      if (starts === 2) {
        expect(onEnd).toHaveBeenCalledTimes(1);
        expect(session.isPressed()).toBe(false);
        if (!acceptReplacement) return false;
      }
      return session.press({ channel: null });
    });
    startAudioServer({ port: 8080, onStart, onEnd, onAudio });
    const handlers: Record<string, (data: Buffer | string) => void> = {};
    mockState.connectionHandler?.({
      on: (event, handler) => {
        handlers[event] = handler;
      },
    });
    try {
      handlers.message(JSON.stringify({ type: "ptt_start", session_id: 1 }));
      expect(session.isPressed()).toBe(true);
      handlers.message(JSON.stringify({ type: "ptt_start", session_id: 2 }));
      expect(session.isPressed()).toBe(acceptReplacement);
      handlers.message(
        encodeBinaryAudioFrame(
          MSG_TYPE_AUDIO_CAPTURE,
          24000,
          false,
          Buffer.alloc(2),
        ),
      );
      expect(onAudio).toHaveBeenCalledTimes(acceptReplacement ? 1 : 0);
      handlers.close("");
      handlers.close("");
      expect(session.isPressed()).toBe(false);
      expect(onEnd).toHaveBeenCalledTimes(acceptReplacement ? 2 : 1);
    } finally {
      await session.close();
    }
  });

  it("starts once from metadata and ends the owning input on socket close", async () => {
    const { startAudioServer } = await import("./audio-ws");
    const onStart = vi.fn(() => true);
    const onEnd = vi.fn();
    const onAudio = vi.fn();
    startAudioServer({ port: 8080, onStart, onEnd, onAudio });
    const handlers: Record<string, (data: Buffer | string) => void> = {};
    mockState.connectionHandler?.({
      on: (event, handler) => {
        handlers[event] = handler;
      },
    });
    handlers.message(JSON.stringify({ type: "ptt_start", session_id: 1 }));
    handlers.message(
      encodeBinaryAudioFrame(
        MSG_TYPE_AUDIO_CAPTURE,
        24000,
        false,
        Buffer.alloc(2),
      ),
    );
    expect(onStart).toHaveBeenCalledTimes(1);
    expect(onAudio).toHaveBeenCalledTimes(1);
    handlers.close("");
    expect(onEnd).toHaveBeenCalledTimes(1);
  });
  it("drops chunks from a rejected input without cancelling the current owner", async () => {
    const { startAudioServer } = await import("./audio-ws");
    const onAudio = vi.fn();
    const onEnd = vi.fn();
    startAudioServer({ port: 8080, onStart: () => false, onAudio, onEnd });
    const handlers: Record<string, (data: Buffer | string) => void> = {};
    mockState.connectionHandler?.({
      on: (event, handler) => {
        handlers[event] = handler;
      },
    });
    handlers.message(JSON.stringify({ type: "ptt_start", session_id: 2 }));
    handlers.message(
      encodeBinaryAudioFrame(
        MSG_TYPE_AUDIO_CAPTURE,
        24000,
        false,
        Buffer.alloc(2),
      ),
    );
    handlers.close("");
    expect(onAudio).not.toHaveBeenCalled();
    expect(onEnd).not.toHaveBeenCalled();
  });
});

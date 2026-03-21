import { randomUUID } from "node:crypto";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  BLOCKED_REASONS,
  COMMS_INTENTS,
  CONTRACT_VERSION,
  type ToolRequest,
  type ToolResponse,
} from "../contracts/index";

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

type AgentEnvelope =
  | {
      type: "handshake";
      version: string;
      role: "agent" | "core";
      auth_token?: string;
    }
  | { type: "tool_request"; payload: ToolRequest }
  | { type: "tool_response"; payload: ToolResponse }
  | { type: "transcript"; text: string; speaker?: string; is_final?: boolean }
  | {
      type: "audio_response";
      audio: string;
      sample_rate: number;
      is_final: boolean;
      trace_id?: string;
    }
  | { type: "agent_status"; state: string }
  | { type: "health"; timestamp: string }
  | { type: "health_ack"; timestamp: string };

const parseEnvelope = (json: string): AgentEnvelope => JSON.parse(json);
const serializeEnvelope = (envelope: AgentEnvelope): string =>
  JSON.stringify(envelope);

describe("IPC Protocol", () => {
  describe("envelope serialization", () => {
    it("serializes handshake envelope", () => {
      const envelope: AgentEnvelope = {
        type: "handshake",
        version: CONTRACT_VERSION,
        role: "agent",
      };

      const json = serializeEnvelope(envelope);
      const parsed = parseEnvelope(json);

      expect(parsed.type).toBe("handshake");
      expect(parsed).toHaveProperty("version", CONTRACT_VERSION);
      expect(parsed).toHaveProperty("role", "agent");
    });

    it("serializes tool_request envelope", () => {
      const traceId = randomUUID();
      const envelope: AgentEnvelope = {
        type: "tool_request",
        payload: {
          version: CONTRACT_VERSION,
          intent: "COMMS.TANKER_REQUEST_REFUEL",
          contextId: "test",
          traceId,
          timestamp: new Date().toISOString(),
        },
      };

      const json = serializeEnvelope(envelope);
      const parsed = parseEnvelope(json);

      expect(parsed.type).toBe("tool_request");
      if (parsed.type === "tool_request") {
        expect(parsed.payload.intent).toBe("COMMS.TANKER_REQUEST_REFUEL");
        expect(parsed.payload.traceId).toBe(traceId);
      }
    });

    it("serializes tool_response envelope", () => {
      const envelope: AgentEnvelope = {
        type: "tool_response",
        payload: {
          version: CONTRACT_VERSION,
          executed: true,
          traceId: randomUUID(),
          timestamp: new Date().toISOString(),
        },
      };

      const json = serializeEnvelope(envelope);
      const parsed = parseEnvelope(json);

      expect(parsed.type).toBe("tool_response");
      if (parsed.type === "tool_response") {
        expect(parsed.payload.executed).toBe(true);
      }
    });

    it("serializes transcript envelope", () => {
      const envelope: AgentEnvelope = {
        type: "transcript",
        text: "Texaco, Viper 1, request refuel",
      };

      const json = serializeEnvelope(envelope);
      const parsed = parseEnvelope(json);

      expect(parsed.type).toBe("transcript");
      if (parsed.type === "transcript") {
        expect(parsed.text).toBe("Texaco, Viper 1, request refuel");
      }
    });

    it("serializes transcript envelope with speaker and is_final", () => {
      const envelope: AgentEnvelope = {
        type: "transcript",
        text: "Texaco, Viper 1, request refuel",
        speaker: "pilot",
        is_final: true,
      };

      const json = serializeEnvelope(envelope);
      const parsed = parseEnvelope(json);

      expect(parsed.type).toBe("transcript");
      if (parsed.type === "transcript") {
        expect(parsed.text).toBe("Texaco, Viper 1, request refuel");
        expect(parsed.speaker).toBe("pilot");
        expect(parsed.is_final).toBe(true);
      }
    });

    it("serializes audio_response envelope", () => {
      const traceId = randomUUID();
      const audioBase64 = "SGVsbG8gV29ybGQ=";
      const envelope: AgentEnvelope = {
        type: "audio_response",
        audio: audioBase64,
        sample_rate: 24000,
        is_final: false,
        trace_id: traceId,
      };

      const json = serializeEnvelope(envelope);
      const parsed = parseEnvelope(json);

      expect(parsed.type).toBe("audio_response");
      if (parsed.type === "audio_response") {
        expect(parsed.audio).toBe(audioBase64);
        expect(parsed.sample_rate).toBe(24000);
        expect(parsed.is_final).toBe(false);
        expect(parsed.trace_id).toBe(traceId);
      }
    });

    it("serializes health envelope", () => {
      const timestamp = new Date().toISOString();
      const envelope: AgentEnvelope = {
        type: "health",
        timestamp,
      };

      const json = serializeEnvelope(envelope);
      const parsed = parseEnvelope(json);

      expect(parsed.type).toBe("health");
      if (parsed.type === "health") {
        expect(parsed.timestamp).toBe(timestamp);
      }
    });

    it("serializes health_ack envelope", () => {
      const envelope: AgentEnvelope = {
        type: "health_ack",
        timestamp: new Date().toISOString(),
      };

      const json = serializeEnvelope(envelope);
      const parsed = parseEnvelope(json);

      expect(parsed.type).toBe("health_ack");
    });
  });

  describe("contract compliance", () => {
    it("uses correct contract version", () => {
      expect(CONTRACT_VERSION).toBe("0.1.0");
    });

    it("includes all comms intents", () => {
      const expectedIntents = [
        "COMMS.TANKER_REQUEST_REFUEL",
        "COMMS.BALL_CALL",
        "COMMS.MARSHAL_CHECKIN",
        "COMMS.TANKER_READY_PRECONTACT",
        "COMMS.TANKER_REFUELING_COMPLETE",
        "COMMS.AWACS_DECLARE",
        "COMMS.AWACS_PICTURE",
        "COMMS.ATC_INBOUND",
        "COMMS.ATC_TOWER_REQUEST_TAKEOFF",
        "COMMS.WINGMAN_REJOIN",
        "COMMS.WINGMAN_ATTACK",
        "COMMS.GROUND_POWER_ON",
      ];

      expectedIntents.forEach((intent) => {
        expect(COMMS_INTENTS).toContain(intent);
      });
    });

    it("includes all blocked reasons", () => {
      const expectedReasons = [
        "INTENT_UNKNOWN",
        "RADIO_NOT_ACTIVE",
        "RADIO_NOT_TUNED",
        "FREQ_NO_RECIPIENT",
        "RECIPIENT_NOT_AVAILABLE",
        "RECIPIENT_MISMATCH",
        "WRONG_INPUT",
        "GROUND_ONLY",
        "COOLDOWN_ACTIVE",
        "KILL_SWITCH_ENABLED",
        "NOT_IMPLEMENTED",
      ];

      expectedReasons.forEach((reason) => {
        expect(BLOCKED_REASONS).toContain(reason);
      });
    });
  });

  describe("tool request structure", () => {
    it("requires version, intent, and contextId", () => {
      const request: ToolRequest = {
        version: CONTRACT_VERSION,
        intent: "COMMS.BALL_CALL",
        contextId: "voice",
      };

      expect(request.version).toBeDefined();
      expect(request.intent).toBeDefined();
      expect(request.contextId).toBeDefined();
    });

    it("supports optional fields", () => {
      const request: ToolRequest = {
        version: CONTRACT_VERSION,
        intent: "COMMS.AWACS_PICTURE",
        contextId: "voice",
        payload: { slots: { awacs_callsign: "Overlord" } },
        traceId: randomUUID(),
        timestamp: new Date().toISOString(),
      };

      expect(request.payload).toBeDefined();
      expect(request.traceId).toBeDefined();
      expect(request.timestamp).toBeDefined();
    });
  });

  describe("tool response structure", () => {
    it("requires version and executed flag", () => {
      const response: ToolResponse = {
        version: CONTRACT_VERSION,
        executed: true,
      };

      expect(response.version).toBeDefined();
      expect(response.executed).toBe(true);
    });

    it("includes blocked reason when not executed", () => {
      const response: ToolResponse = {
        version: CONTRACT_VERSION,
        executed: false,
        blockedReason: "COOLDOWN_ACTIVE",
      };

      expect(response.executed).toBe(false);
      expect(response.blockedReason).toBe("COOLDOWN_ACTIVE");
    });

    it("preserves trace ID from request", () => {
      const traceId = randomUUID();
      const response: ToolResponse = {
        version: CONTRACT_VERSION,
        executed: true,
        traceId,
      };

      expect(response.traceId).toBe(traceId);
    });
  });

  describe("handshake protocol", () => {
    it("agent sends version and role=agent", () => {
      const agentHandshake: AgentEnvelope = {
        type: "handshake",
        version: CONTRACT_VERSION,
        role: "agent",
      };

      expect(agentHandshake.version).toBe(CONTRACT_VERSION);
      expect(agentHandshake.role).toBe("agent");
    });

    it("core responds with version and role=core", () => {
      const coreHandshake: AgentEnvelope = {
        type: "handshake",
        version: CONTRACT_VERSION,
        role: "core",
      };

      expect(coreHandshake.version).toBe(CONTRACT_VERSION);
      expect(coreHandshake.role).toBe("core");
    });

    it("version mismatch should be detectable", () => {
      const agentVersion: string = "0.1.0";
      const coreVersion: string = "0.2.0";

      expect(agentVersion !== coreVersion).toBe(true);
    });
  });

  describe("round-trip simulation", () => {
    it("simulates complete tool request/response cycle", () => {
      const traceId = randomUUID();
      const timestamp = new Date().toISOString();

      const request: ToolRequest = {
        version: CONTRACT_VERSION,
        intent: "COMMS.TANKER_REQUEST_REFUEL",
        contextId: "voice",
        payload: {
          transcript: "Texaco, Viper 1, request refuel",
          slots: { tanker_callsign: "Texaco", own_callsign: "Viper 1" },
        },
        traceId,
        timestamp,
      };

      const requestEnvelope: AgentEnvelope = {
        type: "tool_request",
        payload: request,
      };

      const serialized = serializeEnvelope(requestEnvelope);
      const parsed = parseEnvelope(serialized);

      expect(parsed.type).toBe("tool_request");
      if (parsed.type !== "tool_request") return;

      const response: ToolResponse = {
        version: CONTRACT_VERSION,
        executed: true,
        traceId: parsed.payload.traceId,
        timestamp: new Date().toISOString(),
      };

      const responseEnvelope: AgentEnvelope = {
        type: "tool_response",
        payload: response,
      };

      const responseSerialized = serializeEnvelope(responseEnvelope);
      const responseParsed = parseEnvelope(responseSerialized);

      expect(responseParsed.type).toBe("tool_response");
      if (responseParsed.type === "tool_response") {
        expect(responseParsed.payload.executed).toBe(true);
        expect(responseParsed.payload.traceId).toBe(traceId);
      }
    });
  });
});

// ── Handler-level tests using mock WS server ─────────────────────────

type ConnectionHandler = (socket: {
  on: (event: string, handler: (data: Buffer | string) => void) => void;
  send: (data: string) => void;
  close: (code: number, reason: string) => void;
}) => void;

const mockServerState: {
  connectionHandler: ConnectionHandler | null;
  serverOptions: { host?: string; port: number } | null;
} = { connectionHandler: null, serverOptions: null };

vi.mock("ws", () => {
  type MockWebSocketServerInstance = {
    on: (event: string, handler: ConnectionHandler) => void;
  };

  function MockWebSocketServer(
    this: MockWebSocketServerInstance,
    options: { host?: string; port: number },
  ) {
    mockServerState.serverOptions = options;
    this.on = (event: string, handler: ConnectionHandler): void => {
      if (event === "connection") {
        mockServerState.connectionHandler = handler;
      }
    };
  }
  return { WebSocketServer: MockWebSocketServer };
});

describe("Agent WS server startup", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockServerState.connectionHandler = null;
    mockServerState.serverOptions = null;
    vi.resetModules();
  });

  it("starts server with loopback host and provided port", async () => {
    const { startAgentServer } = await import("./ws");

    startAgentServer({ port: 7201 });

    expect(mockServerState.serverOptions).toEqual({
      host: "127.0.0.1",
      port: 7201,
    });
  });
});

describe("Agent WS handler malformed messages", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockServerState.connectionHandler = null;
    mockServerState.serverOptions = null;
    vi.resetModules();
  });

  function createMockSocket() {
    const messageHandlers: Record<string, (data: Buffer | string) => void> = {};
    const socket = {
      on: (event: string, handler: (data: Buffer | string) => void) => {
        messageHandlers[event] = handler;
      },
      send: vi.fn(),
      close: vi.fn(),
    };
    return { socket, messageHandlers };
  }

  it("drops non-JSON messages without crashing", async () => {
    const { startAgentServer } = await import("./ws");

    startAgentServer({ port: 7201 });

    const { socket, messageHandlers } = createMockSocket();
    mockServerState.connectionHandler?.(socket);

    // Handshake is sent on connection
    expect(socket.send).toHaveBeenCalledTimes(1);

    // Send malformed data — should not throw
    expect(() =>
      messageHandlers.message?.(Buffer.from("not json")),
    ).not.toThrow();
    expect(mockLogger.warn).toHaveBeenCalledWith(
      expect.objectContaining({ err: expect.any(Error) }),
      expect.stringContaining("Failed to parse incoming message"),
    );
  });

  it("drops messages with null parsed value without crashing", async () => {
    const { startAgentServer } = await import("./ws");

    startAgentServer({ port: 7202 });

    const { socket, messageHandlers } = createMockSocket();
    mockServerState.connectionHandler?.(socket);

    // JSON.parse("null") returns null — should be dropped silently
    expect(() => messageHandlers.message?.(Buffer.from("null"))).not.toThrow();
  });

  it("drops messages without a string type field", async () => {
    const { startAgentServer } = await import("./ws");

    startAgentServer({ port: 7203 });

    const { socket, messageHandlers } = createMockSocket();
    mockServerState.connectionHandler?.(socket);

    // Valid JSON but no type field
    expect(() =>
      messageHandlers.message?.(Buffer.from('{"foo":"bar"}')),
    ).not.toThrow();
    // Array — valid JSON but not an envelope
    expect(() =>
      messageHandlers.message?.(Buffer.from("[1,2,3]")),
    ).not.toThrow();
  });
});

// --- Auth token tests ---

describe("Agent WS handler auth token", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockServerState.connectionHandler = null;
    mockServerState.serverOptions = null;
    vi.resetModules();
  });

  function createMockSocket() {
    const messageHandlers: Record<string, (data: Buffer | string) => void> = {};
    const socket = {
      on: (event: string, handler: (data: Buffer | string) => void) => {
        messageHandlers[event] = handler;
      },
      send: vi.fn(),
      close: vi.fn(),
    };
    return { socket, messageHandlers };
  }

  it("rejects non-handshake message before handshake when token configured", async () => {
    const { startAgentServer } = await import("./ws");

    startAgentServer({ port: 7210, token: "test-secret" });

    const { socket, messageHandlers } = createMockSocket();
    mockServerState.connectionHandler?.(socket);

    // Send a transcript message before completing handshake
    const transcriptMsg = JSON.stringify({ type: "transcript", text: "hello" });
    messageHandlers.message?.(Buffer.from(transcriptMsg));

    expect(socket.close).toHaveBeenCalledWith(1008, "Unauthorized");
  });

  it("rejects handshake with wrong token", async () => {
    const { startAgentServer } = await import("./ws");

    startAgentServer({ port: 7211, token: "test-secret" });

    const { socket, messageHandlers } = createMockSocket();
    mockServerState.connectionHandler?.(socket);

    const handshakeMsg = JSON.stringify({
      type: "handshake",
      version: CONTRACT_VERSION,
      role: "core",
      auth_token: "wrong",
    });
    messageHandlers.message?.(Buffer.from(handshakeMsg));

    expect(socket.close).toHaveBeenCalledWith(1008, "Unauthorized");
  });

  it("accepts handshake with correct token", async () => {
    const { startAgentServer } = await import("./ws");

    startAgentServer({ port: 7212, token: "test-secret" });

    const { socket, messageHandlers } = createMockSocket();
    mockServerState.connectionHandler?.(socket);

    const handshakeMsg = JSON.stringify({
      type: "handshake",
      version: CONTRACT_VERSION,
      role: "core",
      auth_token: "test-secret",
    });
    messageHandlers.message?.(Buffer.from(handshakeMsg));

    // Socket must not be closed after a valid handshake
    expect(socket.close).not.toHaveBeenCalled();

    // Subsequent non-handshake messages must be processed (not rejected)
    const healthMsg = JSON.stringify({
      type: "health",
      timestamp: new Date().toISOString(),
    });
    messageHandlers.message?.(Buffer.from(healthMsg));

    // health message triggers a health_ack send (in addition to the initial handshake send)
    expect(socket.send).toHaveBeenCalledTimes(2);
    const lastCall = socket.send.mock.calls[1][0] as string;
    expect(JSON.parse(lastCall)).toMatchObject({ type: "health_ack" });
  });

  it("accepts messages without token when no token configured", async () => {
    const { startAgentServer } = await import("./ws");

    startAgentServer({ port: 7213 });

    const { socket, messageHandlers } = createMockSocket();
    mockServerState.connectionHandler?.(socket);

    // Send a transcript message without performing any handshake first
    const transcriptMsg = JSON.stringify({ type: "transcript", text: "hello" });
    messageHandlers.message?.(Buffer.from(transcriptMsg));

    // No auth rejection — socket should remain open
    expect(socket.close).not.toHaveBeenCalled();
  });
});

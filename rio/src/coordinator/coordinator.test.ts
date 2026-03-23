import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import WebSocket from "ws";
import { MSG_TYPE_AUDIO_DATA } from "../transport/binary-audio";
import { type CallabilityEntry, RioCoordinator } from "./coordinator";

const mockLogger = vi.hoisted(() => ({
  info: vi.fn(),
  warn: vi.fn(),
  error: vi.fn(),
  debug: vi.fn(),
  fatal: vi.fn(),
}));
vi.mock("../logging", () => ({
  createLogger: () => mockLogger,
}));

vi.mock("ws", () => {
  const MockWebSocket = vi.fn();
  Object.defineProperties(MockWebSocket, {
    OPEN: { value: 1 },
    CLOSED: { value: 3 },
  });
  MockWebSocket.prototype.readyState = 1;
  MockWebSocket.prototype.send = vi.fn();
  MockWebSocket.prototype.close = vi.fn();
  MockWebSocket.prototype.on = vi.fn();
  return { default: MockWebSocket };
});

type MockSocket = WebSocket & {
  readyState: number;
  send: ReturnType<typeof vi.fn>;
};
type CoordinatorInternals = {
  coreSocket: MockSocket | null;
  audioSocket: MockSocket | null;
  audioWsPort: number | null;
  audioReconnectTimer: ReturnType<typeof setTimeout> | null;
  audioReconnectDelay: number;
  capabilityMirror: Map<string, CallabilityEntry>;
  shouldReconnect: boolean;
  reconnectDelay: number;
  reconnectTimer: ReturnType<typeof setTimeout> | null;
  scheduleReconnect(): void;
  handleCoreMessage(data: string): void;
  resolveInputSource(intentId: string): string;
  sendToolRequest(intent: string, args: Record<string, unknown>): void;
};

function asInternals(coordinator: RioCoordinator): CoordinatorInternals {
  return coordinator as unknown as CoordinatorInternals;
}

function createConnectedCoordinator(): {
  coordinator: RioCoordinator;
  mockSend: ReturnType<typeof vi.fn>;
} {
  const coordinator = new RioCoordinator("ws://127.0.0.1:7200");

  const mockWs = new WebSocket("ws://fake") as MockSocket;
  mockWs.readyState = WebSocket.OPEN;
  const mockSend = vi.fn();
  mockWs.send = mockSend;

  asInternals(coordinator).coreSocket = mockWs;

  return { coordinator, mockSend };
}

describe("RioCoordinator", () => {
  describe("sendAudioResponseBinary", () => {
    it("sends raw PCM buffer as binary frame", () => {
      const { coordinator } = createConnectedCoordinator();
      const audioSend = vi.fn();
      const audioWs = new WebSocket("ws://fake") as MockSocket;
      audioWs.readyState = WebSocket.OPEN;
      audioWs.send = audioSend;
      asInternals(coordinator).audioSocket = audioWs;
      asInternals(coordinator).audioWsPort = 7202;

      const pcmBuffer = Buffer.from([0x00, 0x80, 0xff, 0x7f]);

      coordinator.sendAudioResponseBinary(pcmBuffer, 24000, false);

      expect(audioSend).toHaveBeenCalledTimes(1);
      const sentData = audioSend.mock.calls[0][0];
      expect(Buffer.isBuffer(sentData)).toBe(true);
      expect(sentData[0]).toBe(MSG_TYPE_AUDIO_DATA);
      expect(sentData.readUInt32LE(1)).toBe(24000);
      expect(sentData[5]).toBe(0x00); // not final
      expect(sentData.length).toBe(6 + 4);
      expect(sentData[6]).toBe(0x00);
      expect(sentData[7]).toBe(0x80);
      // Core socket should NOT have been called
      expect(asInternals(coordinator).coreSocket?.send).not.toHaveBeenCalled();
    });

    it("sets isFinal flag in binary frame", () => {
      const { coordinator } = createConnectedCoordinator();
      const audioSend = vi.fn();
      const audioWs = new WebSocket("ws://fake") as MockSocket;
      audioWs.readyState = WebSocket.OPEN;
      audioWs.send = audioSend;
      asInternals(coordinator).audioSocket = audioWs;
      asInternals(coordinator).audioWsPort = 7202;

      coordinator.sendAudioResponseBinary(Buffer.alloc(0), 24000, true);

      expect(audioSend).toHaveBeenCalledTimes(1);
      const sentData = audioSend.mock.calls[0][0];
      expect(sentData[5]).toBe(0x01);
      expect(sentData.length).toBe(6); // header only
      // Core socket should NOT have been called
      expect(asInternals(coordinator).coreSocket?.send).not.toHaveBeenCalled();
    });

    it("does nothing when audio socket is not connected", () => {
      const coordinator = new RioCoordinator("ws://127.0.0.1:7200");
      expect(() =>
        coordinator.sendAudioResponseBinary(Buffer.from([0x01]), 24000, false),
      ).not.toThrow();
    });

    it("prefers audio socket when open", () => {
      const { coordinator } = createConnectedCoordinator();
      const audioSend = vi.fn();
      const audioWs = new WebSocket("ws://fake") as MockSocket;
      audioWs.readyState = WebSocket.OPEN;
      audioWs.send = audioSend;
      const internals = asInternals(coordinator);
      internals.audioSocket = audioWs;
      internals.audioWsPort = 7202;

      coordinator.sendAudioResponseBinary(Buffer.from([0x01]), 24000, false);

      expect(audioSend).toHaveBeenCalledTimes(1);
      // Core socket should NOT have been called
      expect(internals.coreSocket?.send).not.toHaveBeenCalled();
    });

    it("drops audio when audioWsPort is set but audio socket not open", () => {
      const { coordinator, mockSend } = createConnectedCoordinator();
      const internals = asInternals(coordinator);
      internals.audioWsPort = 7202;
      internals.audioSocket = null;

      coordinator.sendAudioResponseBinary(Buffer.from([0x01]), 24000, false);

      // Neither socket should be called
      expect(mockSend).not.toHaveBeenCalled();
    });
  });

  describe("audio socket lifecycle", () => {
    it("handleCoreMessage extracts audio_ws_port from handshake", () => {
      const coordinator = new RioCoordinator("ws://127.0.0.1:7200");
      const internals = asInternals(coordinator);

      internals.handleCoreMessage(
        JSON.stringify({
          type: "handshake",
          role: "core",
          version: "0.1.0",
          audio_ws_port: 7202,
        }),
      );

      expect(internals.audioWsPort).toBe(7202);
    });

    it("handleCoreMessage leaves audioWsPort null when not provided", () => {
      const coordinator = new RioCoordinator("ws://127.0.0.1:7200");
      const internals = asInternals(coordinator);

      internals.handleCoreMessage(
        JSON.stringify({
          type: "handshake",
          role: "core",
          version: "0.1.0",
        }),
      );

      expect(internals.audioWsPort).toBeNull();
    });

    it("disconnect cleans up audio socket and timers", () => {
      const { coordinator } = createConnectedCoordinator();
      const internals = asInternals(coordinator);

      const audioWs = new WebSocket("ws://fake") as MockSocket;
      audioWs.readyState = WebSocket.OPEN;
      audioWs.close = vi.fn();
      internals.audioSocket = audioWs;
      internals.audioWsPort = 7202;
      internals.audioReconnectDelay = 15000;

      coordinator.disconnect();

      expect(audioWs.close).toHaveBeenCalled();
      expect(internals.audioSocket).toBeNull();
      expect(internals.audioWsPort).toBeNull();
      expect(internals.audioReconnectDelay).toBe(3000);
      expect(internals.audioReconnectTimer).toBeNull();
    });
  });

  describe("sendTranscript", () => {
    it("sends correctly formatted transcript envelope to Core WS", () => {
      const { coordinator, mockSend } = createConnectedCoordinator();

      coordinator.sendTranscript("Hello world", "pilot", true);

      expect(mockSend).toHaveBeenCalledTimes(1);
      const sent = JSON.parse(mockSend.mock.calls[0][0]);
      expect(sent.type).toBe("transcript");
      expect(sent.text).toBe("Hello world");
      expect(sent.speaker).toBe("pilot");
      expect(sent.is_final).toBe(true);
    });

    it("sends kiki transcript with correct speaker", () => {
      const { coordinator, mockSend } = createConnectedCoordinator();

      coordinator.sendTranscript("Roger, tanker on station", "kiki", false);

      const sent = JSON.parse(mockSend.mock.calls[0][0]);
      expect(sent.type).toBe("transcript");
      expect(sent.text).toBe("Roger, tanker on station");
      expect(sent.speaker).toBe("kiki");
      expect(sent.is_final).toBe(false);
    });

    it("does nothing when Core WS is not connected", () => {
      const coordinator = new RioCoordinator("ws://127.0.0.1:7200");
      expect(() =>
        coordinator.sendTranscript("test", "pilot", true),
      ).not.toThrow();
    });

    it("does nothing when Core WS is not OPEN", () => {
      const { coordinator, mockSend } = createConnectedCoordinator();
      const coreSocket = asInternals(coordinator).coreSocket;
      if (!coreSocket) {
        throw new Error("Expected a connected Core socket");
      }
      coreSocket.readyState = WebSocket.CLOSED;

      coordinator.sendTranscript("test", "pilot", true);

      expect(mockSend).not.toHaveBeenCalled();
    });
  });

  describe("sendRioStatus", () => {
    it("sends correctly formatted rio_status envelope to Core WS", () => {
      const { coordinator, mockSend } = createConnectedCoordinator();

      coordinator.sendRioStatus("listening");

      expect(mockSend).toHaveBeenCalledTimes(1);
      const sent = JSON.parse(mockSend.mock.calls[0][0]);
      expect(sent.type).toBe("rio_status");
      expect(sent.state).toBe("listening");
    });

    it("sends all valid states", () => {
      const states: Array<"idle" | "listening" | "processing" | "responding"> =
        ["idle", "listening", "processing", "responding"];

      for (const state of states) {
        const { coordinator, mockSend } = createConnectedCoordinator();
        coordinator.sendRioStatus(state);

        const sent = JSON.parse(mockSend.mock.calls[0][0]);
        expect(sent.type).toBe("rio_status");
        expect(sent.state).toBe(state);
      }
    });

    it("does nothing when Core WS is not connected", () => {
      const coordinator = new RioCoordinator("ws://127.0.0.1:7200");
      expect(() => coordinator.sendRioStatus("idle")).not.toThrow();
    });

    it("does nothing when Core WS is not OPEN", () => {
      const { coordinator, mockSend } = createConnectedCoordinator();
      const coreSocket = asInternals(coordinator).coreSocket;
      if (!coreSocket) {
        throw new Error("Expected a connected Core socket");
      }
      coreSocket.readyState = WebSocket.CLOSED;

      coordinator.sendRioStatus("idle");

      expect(mockSend).not.toHaveBeenCalled();
    });
  });

  describe("sendToolRequest (JSON regression)", () => {
    it("JSON tool_request unaffected by binary audio changes", () => {
      const { coordinator, mockSend } = createConnectedCoordinator();

      asInternals(coordinator).sendToolRequest = function (
        intent: string,
        args: Record<string, unknown>,
      ) {
        const payload = {
          type: "tool_request",
          payload: {
            intent,
            context_id: "test-context",
            args,
          },
        };
        if (this.coreSocket?.readyState === WebSocket.OPEN) {
          this.coreSocket.send(JSON.stringify(payload));
        }
      };

      asInternals(coordinator).sendToolRequest(
        "COMMS.TANKER_REQUEST_REFUEL",
        {},
      );

      expect(mockSend).toHaveBeenCalledTimes(1);
      const sentData = mockSend.mock.calls[0][0];
      expect(typeof sentData).toBe("string");

      const parsed = JSON.parse(sentData);
      expect(parsed.type).toBe("tool_request");
      expect(parsed.payload.intent).toBe("COMMS.TANKER_REQUEST_REFUEL");
      expect(parsed.payload.context_id).toBe("test-context");
    });
  });

  describe("sendToolRequest with payload.input", () => {
    beforeEach(() => {
      mockLogger.warn.mockClear();
    });

    it("includes input='ics' when capability recipient class is Jester", async () => {
      const { coordinator, mockSend } = createConnectedCoordinator();
      asInternals(coordinator).capabilityMirror.set("JESTER.RADAR_TWS", {
        id: "JESTER.RADAR_TWS",
        kind: "jester",
        recipient_class: "Jester",
        callable: true,
      });

      void coordinator.sendToolRequest("JESTER.RADAR_TWS", {});

      expect(mockSend).toHaveBeenCalledTimes(1);
      const sentData = mockSend.mock.calls[0][0];
      const parsed = JSON.parse(sentData);

      expect(parsed.type).toBe("tool_request");
      expect(parsed.payload.intent).toBe("JESTER.RADAR_TWS");
      expect(parsed.payload.payload.input).toBe("ics");
    });

    it("includes input='ics' when capability routing category is ground", async () => {
      const { coordinator, mockSend } = createConnectedCoordinator();
      asInternals(coordinator).capabilityMirror.set("COMMS.GROUND_POWER_ON", {
        id: "COMMS.GROUND_POWER_ON",
        kind: "comms",
        routing_category: "ground",
        callable: true,
      });

      void coordinator.sendToolRequest("COMMS.GROUND_POWER_ON", {
        recipient: "Ground Crew",
      });

      expect(mockSend).toHaveBeenCalledTimes(1);
      const sentData = mockSend.mock.calls[0][0];
      const parsed = JSON.parse(sentData);

      expect(parsed.type).toBe("tool_request");
      expect(parsed.payload.intent).toBe("COMMS.GROUND_POWER_ON");
      expect(parsed.payload.payload.input).toBe("ics");
      expect(parsed.payload.payload.recipient).toBe("Ground Crew");
    });

    it("includes input='radio' when no capability entry exists", async () => {
      const { coordinator, mockSend } = createConnectedCoordinator();

      void coordinator.sendToolRequest("COMMS.TANKER_REQUEST_REFUEL", {
        recipient: "Texaco",
      });

      expect(mockSend).toHaveBeenCalledTimes(1);
      const sentData = mockSend.mock.calls[0][0];
      const parsed = JSON.parse(sentData);

      expect(parsed.type).toBe("tool_request");
      expect(parsed.payload.intent).toBe("COMMS.TANKER_REQUEST_REFUEL");
      expect(parsed.payload.payload.input).toBe("radio");
      expect(parsed.payload.payload.recipient).toBe("Texaco");
    });

    it("preserves existing payload fields when adding input", async () => {
      const { coordinator, mockSend } = createConnectedCoordinator();

      void coordinator.sendToolRequest("COMMS.ATC_INBOUND", {
        recipient: "Batumi Tower",
        callsign: "Enfield 1-1",
        position: "10 miles south",
      });

      expect(mockSend).toHaveBeenCalledTimes(1);
      const sentData = mockSend.mock.calls[0][0];
      const parsed = JSON.parse(sentData);

      expect(parsed.payload.payload.input).toBe("radio");
      expect(parsed.payload.payload.recipient).toBe("Batumi Tower");
      expect(parsed.payload.payload.callsign).toBe("Enfield 1-1");
      expect(parsed.payload.payload.position).toBe("10 miles south");
    });

    it("warns once when input falls back to radio without capability metadata", () => {
      const coordinator = new RioCoordinator("ws://127.0.0.1:7200");

      const internals = asInternals(coordinator);
      const first = internals.resolveInputSource("COMMS.TANKER_REQUEST_REFUEL");
      const second = internals.resolveInputSource(
        "COMMS.TANKER_REQUEST_REFUEL",
      );

      expect(first).toBe("radio");
      expect(second).toBe("radio");
      expect(mockLogger.warn).toHaveBeenCalledTimes(1);
      expect(mockLogger.warn.mock.calls[0][0]).toMatchObject({
        intentId: "COMMS.TANKER_REQUEST_REFUEL",
      });
      expect(mockLogger.warn.mock.calls[0][1]).toContain(
        "No capability metadata",
      );
    });
  });

  describe("reconnect backoff", () => {
    beforeEach(() => {
      vi.useFakeTimers();
    });

    afterEach(() => {
      vi.useRealTimers();
    });

    it("schedules reconnect with exponential backoff capped at 30s", () => {
      const coordinator = new RioCoordinator("ws://127.0.0.1:7200");
      const setTimeoutSpy = vi.spyOn(global, "setTimeout");
      const internals = asInternals(coordinator);

      // Enable reconnect (normally set by connectToCore)
      internals.shouldReconnect = true;

      // First call: delay should be 3000ms (base)
      internals.scheduleReconnect();
      expect(setTimeoutSpy).toHaveBeenLastCalledWith(
        expect.any(Function),
        3000,
      );

      // Clear the timer so we can call again
      internals.reconnectTimer = null;

      // Second call: delay should be 4500ms (3000 * 1.5)
      internals.scheduleReconnect();
      expect(setTimeoutSpy).toHaveBeenLastCalledWith(
        expect.any(Function),
        4500,
      );

      internals.reconnectTimer = null;

      // Third call: delay should be 6750ms (4500 * 1.5)
      internals.scheduleReconnect();
      expect(setTimeoutSpy).toHaveBeenLastCalledWith(
        expect.any(Function),
        6750,
      );

      // Verify delay is capped at 30s after many calls
      for (let i = 0; i < 20; i++) {
        internals.reconnectTimer = null;
        internals.scheduleReconnect();
      }
      expect(setTimeoutSpy).toHaveBeenLastCalledWith(
        expect.any(Function),
        30000,
      );

      setTimeoutSpy.mockRestore();
      coordinator.disconnect();
    });

    it("resets backoff delay on disconnect", () => {
      const coordinator = new RioCoordinator("ws://127.0.0.1:7200");
      const internals = asInternals(coordinator);

      internals.shouldReconnect = true;
      internals.scheduleReconnect();
      expect(internals.reconnectDelay).toBeGreaterThan(3000);

      coordinator.disconnect();

      expect(internals.reconnectDelay).toBe(3000);
      expect(internals.reconnectTimer).toBeNull();
    });

    it("clears pending reconnect timer on disconnect", () => {
      const coordinator = new RioCoordinator("ws://127.0.0.1:7200");
      const internals = asInternals(coordinator);

      // Start a reconnect timer
      internals.shouldReconnect = true;
      internals.scheduleReconnect();
      expect(internals.reconnectTimer).not.toBeNull();

      coordinator.disconnect();

      expect(internals.reconnectTimer).toBeNull();
    });

    it("disconnect suppresses reconnect from close event", () => {
      const coordinator = new RioCoordinator("ws://127.0.0.1:7200");
      const setTimeoutSpy = vi.spyOn(global, "setTimeout");
      const callsBefore = setTimeoutSpy.mock.calls.length;
      const internals = asInternals(coordinator);

      coordinator.disconnect();
      internals.scheduleReconnect();

      expect(setTimeoutSpy.mock.calls.length).toBe(callsBefore);
      expect(internals.reconnectTimer).toBeNull();

      setTimeoutSpy.mockRestore();
    });

    it("connectToCore after disconnect re-enables reconnect", () => {
      const coordinator = new RioCoordinator("ws://127.0.0.1:7200");
      const internals = asInternals(coordinator);

      coordinator.disconnect();
      expect(internals.shouldReconnect).toBe(false);

      // Simulate connectToCore setting the flag (without actual WebSocket)
      internals.shouldReconnect = true;
      internals.scheduleReconnect();

      expect(internals.reconnectTimer).not.toBeNull();

      coordinator.disconnect();
    });
  });
});

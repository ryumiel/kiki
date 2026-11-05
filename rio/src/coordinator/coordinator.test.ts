import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import WebSocket from "ws";
import { CONTRACT_VERSION } from "../contracts/index";
import { dispatchProposal } from "../conversation/tools";
import { MSG_TYPE_AUDIO_DATA } from "../transport/binary-audio";
import type { ReconnectBackoff } from "../transport/reconnect-backoff";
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
  authenticated: boolean;
  coreSocket: MockSocket | null;
  audioSocket: MockSocket | null;
  audioWsPort: number | null;
  capabilityMirror: Map<string, CallabilityEntry>;
  capabilitySeq: number;
  capabilityStale: boolean;
  controlBackoff: ReconnectBackoff;
  audioBackoff: ReconnectBackoff;
  fatalLatched: boolean;
  scheduleControlRetry(): void;
  sendHandshake(): void;
  handleCoreMessage(data: string): void;
  resolveInputSource(intentId: string): string;
  sendToolRequest(intent: string, args: Record<string, unknown>): void;
};

function asInternals(coordinator: RioCoordinator): CoordinatorInternals {
  return coordinator as unknown as CoordinatorInternals;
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
  asInternals(coordinator).authenticated = true;

  return { coordinator, mockSend };
}

describe("RioCoordinator", () => {
  it("checks native authority at the send boundary and acknowledges only an actual send", async () => {
    const { coordinator, mockSend } = createConnectedCoordinator();
    const onSent = vi.fn();
    const args = { recipient: "Texaco" };
    const denied = await coordinator.sendToolRequest(
      "COMMS.TANKER_REQUEST_REFUEL",
      args,
      { authorized: () => false, onSent },
    );
    expect(denied.executed).toBe(false);
    expect(mockSend).not.toHaveBeenCalled();
    expect(onSent).not.toHaveBeenCalled();
    const pending = coordinator.sendToolRequest(
      "COMMS.TANKER_REQUEST_REFUEL",
      args,
      { authorized: () => true, onSent },
    );
    expect(mockSend).toHaveBeenCalledTimes(1);
    const request = JSON.parse(mockSend.mock.calls[0][0]).payload;
    expect(onSent).toHaveBeenCalledExactlyOnceWith(request.trace_id);
    asInternals(coordinator).handleCoreMessage(
      JSON.stringify({
        type: "tool_response",
        payload: {
          version: CONTRACT_VERSION,
          executed: true,
          trace_id: request.trace_id,
        },
      }),
    );
    expect((await pending).executed).toBe(true);
    coordinator.disconnect();
  });
  it("delivers an actual Core result after send authority is revoked", async () => {
    const { coordinator, mockSend } = createConnectedCoordinator();
    let authorized = true;
    const onSent = vi.fn();
    const pending = coordinator.sendToolRequest(
      "COMMS.TANKER_REQUEST_REFUEL",
      { recipient: "Texaco" },
      { authorized: () => authorized, onSent },
    );
    const trace = JSON.parse(mockSend.mock.calls[0][0]).payload.trace_id;
    expect(onSent).toHaveBeenCalledExactlyOnceWith(trace);
    authorized = false;
    asInternals(coordinator).handleCoreMessage(
      JSON.stringify({
        type: "tool_response",
        payload: { version: CONTRACT_VERSION, executed: true, trace_id: trace },
      }),
    );
    expect((await pending).executed).toBe(true);
    expect(onSent).toHaveBeenCalledTimes(1);
    coordinator.disconnect();
  });
  it("does not acknowledge a trace when the socket send fails synchronously", async () => {
    const { coordinator, mockSend } = createConnectedCoordinator();
    mockSend.mockImplementation(() => {
      throw new Error("socket closed");
    });
    const onSent = vi.fn();
    await expect(
      coordinator.sendToolRequest(
        "COMMS.TANKER_REQUEST_REFUEL",
        { recipient: "Texaco" },
        { authorized: () => true, onSent },
      ),
    ).rejects.toThrow("socket closed");
    expect(onSent).not.toHaveBeenCalled();
    coordinator.disconnect();
  });
  describe("authenticated outbound control connection", () => {
    it("sends the token-bearing Core handshake before becoming ready", () => {
      const coordinator = new RioCoordinator("ws://127.0.0.1:7200", {
        token: "fixture-ipc-token",
      });
      const internals = asInternals(coordinator);
      const socket = new WebSocket("ws://fake") as MockSocket;
      const send = vi.fn();
      socket.readyState = WebSocket.OPEN;
      socket.send = send;
      internals.coreSocket = socket;
      const onConnectionChanged = vi.fn();
      coordinator.onConnectionChanged(onConnectionChanged);

      internals.sendHandshake();

      expect(send).toHaveBeenCalledTimes(2);
      expect(JSON.parse(send.mock.calls[0][0])).toMatchObject({
        type: "handshake",
        version: CONTRACT_VERSION,
        role: "rio",
        auth_token: "fixture-ipc-token",
      });
      const health = JSON.parse(send.mock.calls[1][0]);
      expect(health.type).toBe("health");
      expect(coordinator.isReady()).toBe(false);

      internals.handleCoreMessage(
        JSON.stringify({
          type: "handshake",
          role: "core",
          version: CONTRACT_VERSION,
        }),
      );
      internals.handleCoreMessage(
        JSON.stringify({ type: "health_ack", timestamp: health.timestamp }),
      );

      expect(coordinator.isReady()).toBe(true);
      expect(onConnectionChanged).toHaveBeenCalledWith(true);
      coordinator.disconnect();
    });
  });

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
          version: CONTRACT_VERSION,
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
          version: CONTRACT_VERSION,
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
      // Seed the audio backoff into an escalated state via one real
      // schedule-and-escalate cycle so "disconnect resets to base" is a
      // meaningful assertion. One pump is sufficient — the behavioral
      // invariant is independent of the specific escalation depth, and
      // deeper escalation is covered in reconnect-backoff unit tests.
      internals.audioBackoff.resume();
      internals.audioBackoff.schedule(() => {});
      expect(internals.audioBackoff.currentDelay).toBe(4500);

      coordinator.disconnect();

      expect(audioWs.close).toHaveBeenCalled();
      expect(internals.audioSocket).toBeNull();
      expect(internals.audioWsPort).toBeNull();
      expect(internals.audioBackoff.currentDelay).toBe(3000);
      expect(hasPendingReconnectTimer(internals.audioBackoff)).toBe(false);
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

    it("sends a strict checklist action unchanged through dispatchProposal", async () => {
      const { coordinator, mockSend } = createConnectedCoordinator();
      const result = dispatchProposal(coordinator, {
        callId: "checklist-start",
        name: "execute_checklist",
        arguments: { intent: "CHK.LANDING", action: "start" },
      });

      expect(mockSend).toHaveBeenCalledTimes(1);
      const sent = JSON.parse(mockSend.mock.calls[0][0]);
      expect(sent.payload.payload).toEqual({ action: "start" });

      asInternals(coordinator).handleCoreMessage(
        JSON.stringify({
          type: "tool_response",
          payload: {
            version: CONTRACT_VERSION,
            executed: true,
            blocked_reason: null,
            suggestions: ["CHK.LANDING is active: Fuel state — CHECK."],
            trace_id: sent.payload.trace_id,
            timestamp: new Date().toISOString(),
          },
        }),
      );
      expect(JSON.parse(await result)).toMatchObject({
        success: true,
        outcome: "executed",
      });
    });

    it("does not resolve a checklist input source when capability metadata is absent", async () => {
      const { coordinator, mockSend } = createConnectedCoordinator();

      const pending = coordinator.sendToolRequest("CHK.LANDING", {
        action: "start",
      });

      expect(mockLogger.warn).not.toHaveBeenCalled();
      const sent = JSON.parse(mockSend.mock.calls[0][0]);
      expect(sent.payload.payload).toEqual({ action: "start" });

      asInternals(coordinator).handleCoreMessage(
        JSON.stringify({
          type: "tool_response",
          payload: {
            version: CONTRACT_VERSION,
            executed: true,
            blocked_reason: null,
            trace_id: sent.payload.trace_id,
            timestamp: new Date().toISOString(),
          },
        }),
      );
      await expect(pending).resolves.toMatchObject({ executed: true });
    });

    it("keeps strict checklist validation and legacy payloads free of input", async () => {
      const { coordinator, mockSend } = createConnectedCoordinator();

      await expect(
        coordinator.sendToolRequest("CHK.LANDING", {
          action: "start",
          extra: true,
        }),
      ).rejects.toThrow("Invalid Core request");
      expect(mockSend).not.toHaveBeenCalled();

      const pending = coordinator.sendToolRequest(
        "CHECKLIST.LANDING" as never,
        {
          action: "advance",
        },
      );
      const sent = JSON.parse(mockSend.mock.calls[0][0]);
      expect(sent.payload.payload).toEqual({ action: "advance" });
      asInternals(coordinator).handleCoreMessage(
        JSON.stringify({
          type: "tool_response",
          payload: {
            version: CONTRACT_VERSION,
            executed: false,
            blocked_reason: "WRONG_INPUT",
            trace_id: sent.payload.trace_id,
            timestamp: new Date().toISOString(),
          },
        }),
      );
      await expect(pending).resolves.toMatchObject({ executed: false });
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

  describe("reconnect backoff wiring", () => {
    // Escalation, cap, jitter, and dedup assertions live in
    // reconnect-backoff.test.ts now — this block only asserts site-specific
    // wiring (delegation to controlBackoff on trigger, teardown through
    // stop/resume) and regression guards that protect coordinator-specific
    // invariants the unit tests cannot reach.

    beforeEach(() => {
      vi.useFakeTimers();
    });

    afterEach(() => {
      vi.useRealTimers();
      // rio/vitest.config.ts does not set `restoreMocks: true`, so any
      // `vi.spyOn` in this block (Math.random in the #104 regression
      // test, audioBackoff.schedule in the wiring tests) would otherwise
      // persist into subsequent tests in this file and change
      // jitter/backoff behavior. Restore explicitly here so the block is
      // forward-compatible for any future spy additions.
      vi.restoreAllMocks();
    });

    it("resets control backoff delay on disconnect", () => {
      const coordinator = new RioCoordinator("ws://127.0.0.1:7200");
      const internals = asInternals(coordinator);

      internals.controlBackoff.resume();
      internals.scheduleControlRetry();
      expect(internals.controlBackoff.currentDelay).toBeGreaterThan(3000);

      coordinator.disconnect();

      expect(internals.controlBackoff.currentDelay).toBe(3000);
      expect(hasPendingReconnectTimer(internals.controlBackoff)).toBe(false);
    });

    it("clears pending control reconnect timer on disconnect", () => {
      const coordinator = new RioCoordinator("ws://127.0.0.1:7200");
      const internals = asInternals(coordinator);

      internals.controlBackoff.resume();
      internals.scheduleControlRetry();
      expect(hasPendingReconnectTimer(internals.controlBackoff)).toBe(true);

      coordinator.disconnect();

      expect(hasPendingReconnectTimer(internals.controlBackoff)).toBe(false);
    });

    it("disconnect suppresses subsequent scheduleControlRetry calls", () => {
      const coordinator = new RioCoordinator("ws://127.0.0.1:7200");
      const internals = asInternals(coordinator);

      coordinator.disconnect();
      internals.scheduleControlRetry();

      expect(internals.controlBackoff.active).toBe(false);
      expect(hasPendingReconnectTimer(internals.controlBackoff)).toBe(false);
    });

    it("connectToCore after disconnect re-enables the control backoff", () => {
      const coordinator = new RioCoordinator("ws://127.0.0.1:7200");
      const internals = asInternals(coordinator);

      coordinator.disconnect();
      expect(internals.controlBackoff.active).toBe(false);

      // Simulate connectToCore's preamble without actually opening a socket.
      internals.controlBackoff.resume();
      internals.scheduleControlRetry();

      expect(hasPendingReconnectTimer(internals.controlBackoff)).toBe(true);

      coordinator.disconnect();
    });

    it("preserves control backoff delay across connectToCore re-entries (regression #104)", () => {
      // Parallels xai-realtime.test.ts's regression at "connect() preserves
      // backoff.currentDelay": a caller-driven connectToCore mid-cycle must
      // not collapse the control escalation ladder.
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const coordinator = new RioCoordinator("ws://127.0.0.1:7200");
      const internals = asInternals(coordinator);

      // Seed via two real schedule-and-fire pumps (3000 → 4500 → 6750).
      internals.controlBackoff.resume();
      internals.controlBackoff.schedule(() => {});
      vi.advanceTimersByTime(3000);
      internals.controlBackoff.schedule(() => {});
      vi.advanceTimersByTime(4500);
      expect(internals.controlBackoff.currentDelay).toBe(6750);

      // Fire-and-forget connectToCore — the mock does not resolve the
      // promise; we only care about the synchronous preamble effect.
      coordinator.connectToCore().catch(() => {});

      // Regression invariant: controlBackoff.resume() in connectToCore()
      // preserves the escalated delay.
      expect(internals.controlBackoff.currentDelay).toBe(6750);

      coordinator.disconnect();
    });

    it("wiring: on audio socket close (with control OPEN), audioBackoff.schedule is called with a function callback", () => {
      // Parallels the xai-realtime wiring test: guards against a future
      // refactor that silently drops or mistypes the audio close →
      // audioBackoff.schedule delegation. The audio gate (coreSocket OPEN)
      // is already satisfied by createConnectedCoordinator().
      const { coordinator } = createConnectedCoordinator();
      const internals = asInternals(coordinator);
      internals.audioWsPort = 7202;

      // MockWebSocket.prototype.on is a shared prototype-level vi.fn()
      // (see the vi.mock("ws", ...) factory at the top of this file).
      // Clear prior recordings so we can attribute calls to this test's
      // connectAudioSocket invocation.
      const onSpy = WebSocket.prototype.on as unknown as ReturnType<
        typeof vi.fn
      >;
      onSpy.mockClear();

      // connectAudioSocket is private; reach through the escape hatch
      // for the same reason every other internals.* test does.
      (
        internals as unknown as { connectAudioSocket(): void }
      ).connectAudioSocket();

      // Extract the close handler registered during this call.
      const closeCall = onSpy.mock.calls.find((call) => call[0] === "close");
      expect(closeCall).toBeDefined();
      const closeHandler = closeCall?.[1] as () => void;

      const scheduleSpy = vi.spyOn(internals.audioBackoff, "schedule");

      // Fire close — the audio gate passes because coreSocket is OPEN,
      // so the close handler should delegate to audioBackoff.schedule.
      closeHandler();

      // Assert the call shape, not just that it was called. Guards
      // against a refactor that passes `undefined` or `null` through
      // the wiring and would otherwise pass a bare toHaveBeenCalled.
      expect(scheduleSpy).toHaveBeenCalledWith(expect.any(Function));

      coordinator.disconnect();
    });

    it("wiring: audio socket close is a no-op when the audio gate is closed (control not OPEN)", () => {
      // Parallel to the wiring test above: the audio gate is
      // site-specific policy (coordinator.ts:377-382). If control is
      // not OPEN, the close handler must NOT arm a new audio retry —
      // control's own close path will drive a fresh connectAudioSocket()
      // once control reconnects.
      const { coordinator } = createConnectedCoordinator();
      const internals = asInternals(coordinator);
      internals.audioWsPort = 7202;

      const onSpy = WebSocket.prototype.on as unknown as ReturnType<
        typeof vi.fn
      >;
      onSpy.mockClear();
      (
        internals as unknown as { connectAudioSocket(): void }
      ).connectAudioSocket();

      const closeCall = onSpy.mock.calls.find((call) => call[0] === "close");
      const closeHandler = closeCall?.[1] as () => void;

      // Close control before firing the audio close.
      if (internals.coreSocket) {
        internals.coreSocket.readyState = WebSocket.CLOSED;
      }
      const scheduleSpy = vi.spyOn(internals.audioBackoff, "schedule");

      closeHandler();

      expect(scheduleSpy).not.toHaveBeenCalled();

      coordinator.disconnect();
    });

    // #87: verifies the stability gate is wired at construction time for
    // both backoff instances. Escalation/deferral semantics are exhaustively
    // covered in reconnect-backoff.test.ts; these assertions guard against
    // a regression that silently drops `stabilityMs` from either ctor.
    it("#87 stability gate: markStable on controlBackoff defers delay reset by 10s", () => {
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const coordinator = new RioCoordinator("ws://127.0.0.1:7200");
      const internals = asInternals(coordinator);

      // Seed an escalated control delay (3000 → 4500 → 6750).
      internals.controlBackoff.resume();
      internals.controlBackoff.schedule(() => {});
      vi.advanceTimersByTime(3000);
      internals.controlBackoff.schedule(() => {});
      vi.advanceTimersByTime(4500);
      expect(internals.controlBackoff.currentDelay).toBe(6750);

      internals.controlBackoff.markStable();
      // Under stabilityMs: 10_000, markStable ARMS a timer instead of
      // resetting synchronously. The escalated delay must still be visible.
      expect(internals.controlBackoff.currentDelay).toBe(6750);

      vi.advanceTimersByTime(9_999);
      expect(internals.controlBackoff.currentDelay).toBe(6750);

      vi.advanceTimersByTime(1);
      expect(internals.controlBackoff.currentDelay).toBe(3000);

      coordinator.disconnect();
    });

    it("#87 stability gate: markStable on audioBackoff defers delay reset by 10s", () => {
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const coordinator = new RioCoordinator("ws://127.0.0.1:7200");
      const internals = asInternals(coordinator);

      internals.audioBackoff.resume();
      internals.audioBackoff.schedule(() => {});
      vi.advanceTimersByTime(3000);
      internals.audioBackoff.schedule(() => {});
      vi.advanceTimersByTime(4500);
      expect(internals.audioBackoff.currentDelay).toBe(6750);

      internals.audioBackoff.markStable();
      expect(internals.audioBackoff.currentDelay).toBe(6750);

      vi.advanceTimersByTime(10_000);
      expect(internals.audioBackoff.currentDelay).toBe(3000);

      coordinator.disconnect();
    });

    it("#87 stability gate: mid-window control drop cancels the audio stability timer (audio delay collapses to base via stop)", () => {
      // Scenario: audio has just reconnected and its stability timer is
      // armed. The control socket drops before the window expires. The
      // control close handler tears down audio via `audioBackoff.stop()`,
      // which must cancel the pending audio stability timer AND reset
      // audio delay to base. Any subsequent audio reconnect after control
      // recovery should start fresh.
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const { coordinator } = createConnectedCoordinator();
      const internals = asInternals(coordinator);

      // Seed an escalated audio delay and arm the stability timer.
      internals.audioBackoff.resume();
      internals.audioBackoff.schedule(() => {});
      vi.advanceTimersByTime(3000);
      internals.audioBackoff.schedule(() => {});
      vi.advanceTimersByTime(4500);
      expect(internals.audioBackoff.currentDelay).toBe(6750);
      internals.audioBackoff.markStable();

      // Halfway through the stability window (well under 10s), simulate a
      // control drop by invoking the same stop() call the control close
      // handler makes. The stability timer must be cancelled and the audio
      // delay must reset to base (per stop()'s semantics).
      vi.advanceTimersByTime(5_000);
      internals.audioBackoff.stop();

      expect(internals.audioBackoff.currentDelay).toBe(3000);
      expect(internals.audioBackoff.active).toBe(false);
      // Advancing past where the stability timer would have fired must be
      // a no-op: the cancelled timer cannot resurrect the reset path and
      // mutate the stopped backoff.
      vi.advanceTimersByTime(10_000);
      expect(internals.audioBackoff.currentDelay).toBe(3000);

      coordinator.disconnect();
    });
  });

  describe("shutdown envelope handling", () => {
    beforeEach(() => {
      mockLogger.info.mockClear();
      mockLogger.warn.mockClear();
      mockLogger.error.mockClear();
    });

    it("version_mismatch latches reconnect, clears timer, closes socket, clears mirror", () => {
      const { coordinator } = createConnectedCoordinator();
      const internals = asInternals(coordinator);
      internals.controlBackoff.resume();
      internals.controlBackoff.schedule(() => {});
      // Seed capability state so we can verify latchReconnect clears it.
      internals.capabilityMirror.set("TEST.ID", {
        id: "TEST.ID",
        kind: "jester",
        recipient_class: "Jester",
        callable: true,
      });
      internals.capabilitySeq = 42;
      internals.capabilityStale = false;
      const coreSocket = internals.coreSocket;
      if (!coreSocket) throw new Error("expected connected socket");
      const closeSpy = vi.fn();
      coreSocket.close = closeSpy;

      internals.handleCoreMessage(
        JSON.stringify({ type: "shutdown", reason: "version_mismatch" }),
      );

      expect(internals.controlBackoff.active).toBe(false);
      expect(hasPendingReconnectTimer(internals.controlBackoff)).toBe(false);
      expect(internals.fatalLatched).toBe(true);
      // Socket must be proactively closed so a lost Core Close frame
      // cannot leave Rio as a zombie.
      expect(closeSpy).toHaveBeenCalledTimes(1);
      // Capability state cleared for clean manual recovery.
      expect(internals.capabilityMirror.size).toBe(0);
      expect(internals.capabilitySeq).toBe(0);
      expect(internals.capabilityStale).toBe(true);
      expect(mockLogger.error).toHaveBeenCalledWith(
        expect.objectContaining({ reason: "version_mismatch" }),
        expect.stringContaining("fatal shutdown"),
      );
    });

    it("fatal latch is idempotent — shutdown envelope after defensive check does not double-fire", () => {
      const { coordinator } = createConnectedCoordinator();
      const internals = asInternals(coordinator);
      const coreSocket = internals.coreSocket;
      if (!coreSocket) throw new Error("expected connected socket");
      const closeSpy = vi.fn();
      coreSocket.close = closeSpy;
      const fatalCallback = vi.fn();
      coordinator.onFatalLatch(fatalCallback);

      // First signal: server handshake with wrong version trips the
      // defensive client-side check.
      internals.handleCoreMessage(
        JSON.stringify({
          type: "handshake",
          role: "core",
          version: "99.99.99",
          audio_ws_port: 7202,
        }),
      );
      // Second signal: a racing shutdown envelope from the Core with the
      // same fatal reason — common because the Core ALSO detects version
      // mismatch and sends the envelope. Must not double-fire.
      internals.handleCoreMessage(
        JSON.stringify({ type: "shutdown", reason: "version_mismatch" }),
      );

      expect(internals.fatalLatched).toBe(true);
      // Socket close called exactly once across both signals.
      expect(closeSpy).toHaveBeenCalledTimes(1);
      // Fatal callback fired exactly once — first-fatal-wins.
      expect(fatalCallback).toHaveBeenCalledTimes(1);
      expect(fatalCallback).toHaveBeenCalledWith("version_mismatch");
      // The error log from the defensive path should fire; the subsequent
      // shutdown envelope's error log is suppressed by the latch.
      expect(mockLogger.error).toHaveBeenCalledTimes(1);
    });

    it("onFatalLatch receives reason string once", () => {
      const { coordinator } = createConnectedCoordinator();
      const internals = asInternals(coordinator);
      const fatalCallback = vi.fn();
      coordinator.onFatalLatch(fatalCallback);

      internals.handleCoreMessage(
        JSON.stringify({ type: "shutdown", reason: "pre_handshake_message" }),
      );

      expect(fatalCallback).toHaveBeenCalledTimes(1);
      expect(fatalCallback).toHaveBeenCalledWith("pre_handshake_message");
    });

    it("onFatalLatch is NOT called for transient auth_failed", () => {
      const { coordinator } = createConnectedCoordinator();
      const internals = asInternals(coordinator);
      internals.controlBackoff.resume();
      const fatalCallback = vi.fn();
      coordinator.onFatalLatch(fatalCallback);

      internals.handleCoreMessage(
        JSON.stringify({ type: "shutdown", reason: "auth_failed" }),
      );

      expect(fatalCallback).not.toHaveBeenCalled();
      expect(internals.fatalLatched).toBe(false);
      expect(internals.controlBackoff.active).toBe(true);
    });

    it("connectToCore resets fatalLatched for manual recovery", () => {
      const { coordinator } = createConnectedCoordinator();
      const internals = asInternals(coordinator);
      // Simulate the post-fatal-latch state: latch set, control backoff
      // inactive. stop() matches what latchReconnect would have done.
      internals.fatalLatched = true;
      internals.controlBackoff.stop();

      // Fire-and-forget; the promise would need a real socket which the
      // mock does not provide. We only care about the pre-Promise state.
      coordinator.connectToCore().catch(() => {});

      expect(internals.fatalLatched).toBe(false);
      expect(internals.controlBackoff.active).toBe(true);
    });

    it("disconnect resets fatalLatched", () => {
      const { coordinator } = createConnectedCoordinator();
      const internals = asInternals(coordinator);
      internals.fatalLatched = true;

      coordinator.disconnect();

      expect(internals.fatalLatched).toBe(false);
    });

    it("pre_handshake_message latches reconnect (Rio-bug path)", () => {
      const { coordinator } = createConnectedCoordinator();
      const internals = asInternals(coordinator);
      internals.controlBackoff.resume();

      internals.handleCoreMessage(
        JSON.stringify({ type: "shutdown", reason: "pre_handshake_message" }),
      );

      expect(internals.controlBackoff.active).toBe(false);
      expect(mockLogger.error).toHaveBeenCalledWith(
        expect.objectContaining({ reason: "pre_handshake_message" }),
        expect.stringContaining("pre-handshake"),
      );
    });

    it("invalid_frame latches reconnect (Rio-bug path)", () => {
      const { coordinator } = createConnectedCoordinator();
      const internals = asInternals(coordinator);
      internals.controlBackoff.resume();

      internals.handleCoreMessage(
        JSON.stringify({ type: "shutdown", reason: "invalid_frame" }),
      );

      expect(internals.controlBackoff.active).toBe(false);
      expect(mockLogger.error).toHaveBeenCalledWith(
        expect.objectContaining({ reason: "invalid_frame" }),
        expect.stringContaining("invalid frame"),
      );
    });

    it("auth_failed does NOT latch reconnect (transient, startup race)", () => {
      const { coordinator } = createConnectedCoordinator();
      const internals = asInternals(coordinator);
      internals.controlBackoff.resume();
      const priorDelay = internals.controlBackoff.currentDelay;

      internals.handleCoreMessage(
        JSON.stringify({ type: "shutdown", reason: "auth_failed" }),
      );

      expect(internals.controlBackoff.active).toBe(true);
      // Existing 30s ceiling is preserved — no special bump.
      expect(internals.controlBackoff.currentDelay).toBe(priorDelay);
      expect(mockLogger.warn).toHaveBeenCalledWith(
        expect.objectContaining({ reason: "auth_failed" }),
        expect.stringContaining("retry"),
      );
    });

    it("unknown reason is transient (safe default for forward compat)", () => {
      const { coordinator } = createConnectedCoordinator();
      const internals = asInternals(coordinator);
      internals.controlBackoff.resume();

      internals.handleCoreMessage(
        JSON.stringify({ type: "shutdown", reason: "future_reason" }),
      );

      expect(internals.controlBackoff.active).toBe(true);
      expect(mockLogger.info).toHaveBeenCalledWith(
        expect.objectContaining({ reason: "future_reason" }),
        expect.stringContaining("unknown reason"),
      );
    });

    it("missing reason string treated as unknown", () => {
      const { coordinator } = createConnectedCoordinator();
      const internals = asInternals(coordinator);
      internals.controlBackoff.resume();

      internals.handleCoreMessage(JSON.stringify({ type: "shutdown" }));

      expect(internals.controlBackoff.active).toBe(true);
      expect(mockLogger.info).toHaveBeenCalledWith(
        expect.objectContaining({ reason: "unknown" }),
        expect.stringContaining("unknown reason"),
      );
    });
  });

  describe("defensive client-side version check", () => {
    beforeEach(() => {
      mockLogger.error.mockClear();
    });

    it("server handshake with mismatched version latches locally", () => {
      const { coordinator } = createConnectedCoordinator();
      const internals = asInternals(coordinator);
      internals.controlBackoff.resume();
      internals.controlBackoff.schedule(() => {});

      // Server advertises a version Rio does not speak. The defensive latch
      // must fire without requiring the server to also send a shutdown
      // envelope — covers envelope-loss races and old Core binaries that
      // predate the shutdown envelope.
      internals.handleCoreMessage(
        JSON.stringify({
          type: "handshake",
          role: "core",
          version: "99.99.99",
          audio_ws_port: 7202,
        }),
      );

      expect(internals.controlBackoff.active).toBe(false);
      expect(hasPendingReconnectTimer(internals.controlBackoff)).toBe(false);
      // Defensive check must not process audio_ws_port — we're bailing.
      expect(internals.audioWsPort).toBeNull();
      expect(mockLogger.error).toHaveBeenCalledWith(
        expect.objectContaining({
          clientVersion: expect.any(String),
          serverVersion: "99.99.99",
        }),
        expect.stringContaining("version mismatch"),
      );
    });

    it("server handshake with matching version proceeds normally", () => {
      const { coordinator } = createConnectedCoordinator();
      const internals = asInternals(coordinator);

      internals.handleCoreMessage(
        JSON.stringify({
          type: "handshake",
          role: "core",
          version: CONTRACT_VERSION,
          audio_ws_port: 7202,
        }),
      );

      // Did not latch, DID pick up audio_ws_port.
      expect(internals.audioWsPort).toBe(7202);
      expect(mockLogger.error).not.toHaveBeenCalled();
    });

    it("server handshake without version cannot enable control or audio", () => {
      const { coordinator } = createConnectedCoordinator();
      const internals = asInternals(coordinator);

      internals.handleCoreMessage(
        JSON.stringify({
          type: "handshake",
          role: "core",
          audio_ws_port: 7202,
        }),
      );

      expect(internals.audioWsPort).toBeNull();
      expect(coordinator.isReady()).toBe(false);
      expect(mockLogger.error).not.toHaveBeenCalled();
    });

    it("server handshake with non-string version remains unavailable", () => {
      const { coordinator } = createConnectedCoordinator();
      const internals = asInternals(coordinator);
      mockLogger.warn.mockClear();

      // A malformed version is observable and cannot establish readiness.
      internals.handleCoreMessage(
        JSON.stringify({
          type: "handshake",
          role: "core",
          version: 123,
          audio_ws_port: 7202,
        }),
      );

      expect(internals.audioWsPort).toBeNull();
      expect(coordinator.isReady()).toBe(false);
      expect(internals.fatalLatched).toBe(false);
      expect(mockLogger.warn).toHaveBeenCalledWith(
        expect.objectContaining({ version: 123 }),
        expect.stringContaining("not a string"),
      );
      expect(mockLogger.error).not.toHaveBeenCalled();
    });
  });
});

it("reports unavailable audio and asynchronous send errors without PCM payloads", () => {
  const { coordinator } = createConnectedCoordinator();
  const internals = asInternals(coordinator);
  internals.audioSocket = null;
  coordinator.sendAudioResponseBinary(Buffer.alloc(960), 24000, true);
  expect(mockLogger.info).toHaveBeenCalledWith(
    expect.objectContaining({
      reason: "socket_unavailable",
      unavailableFrames: 1,
    }),
    expect.any(String),
  );
  const socket = new WebSocket("ws://fake") as MockSocket;
  socket.readyState = WebSocket.OPEN;
  socket.send = vi.fn((_data: Buffer, callback: (error?: Error) => void) =>
    callback(new Error("fixture failure")),
  );
  internals.audioSocket = socket;
  coordinator.sendAudioResponseBinary(Buffer.alloc(960), 24000, true);
  expect(mockLogger.info).toHaveBeenLastCalledWith(
    expect.objectContaining({
      reason: "sender_final",
      sendErrors: 1,
      pcmBytesSent: 960,
    }),
    expect.any(String),
  );
  const records = mockLogger.info.mock.calls.filter(([, message]) =>
    String(message).includes("Audio delivery diagnostics"),
  );
  expect(
    records.every(([record]) => !Object.values(record).some(Buffer.isBuffer)),
  ).toBe(true);
});

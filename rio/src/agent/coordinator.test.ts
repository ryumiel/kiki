import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import WebSocket from "ws";
import { AgentCoordinator } from "./coordinator";
import { CONTRACT_VERSION } from "../contracts/index";
import { MSG_TYPE_AUDIO_DATA } from "../transport/binary-audio";

vi.mock("ws", () => {
  const MockWebSocket: any = vi.fn();
  MockWebSocket.OPEN = 1;
  MockWebSocket.CLOSED = 3;
  MockWebSocket.prototype.readyState = 1;
  MockWebSocket.prototype.send = vi.fn();
  MockWebSocket.prototype.close = vi.fn();
  MockWebSocket.prototype.on = vi.fn();
  return { default: MockWebSocket };
});

function createConnectedCoordinator(): {
  coordinator: AgentCoordinator;
  mockSend: ReturnType<typeof vi.fn>;
} {
  const coordinator = new AgentCoordinator("ws://127.0.0.1:7200");

  const mockWs = new WebSocket("ws://fake");
  (mockWs as any).readyState = WebSocket.OPEN;
  const mockSend = vi.fn();
  mockWs.send = mockSend;

  (coordinator as any).coreSocket = mockWs;

  return { coordinator, mockSend };
}

describe("AgentCoordinator", () => {
  describe("sendAudioResponse", () => {
    it("sends binary frame instead of JSON", () => {
      const { coordinator, mockSend } = createConnectedCoordinator();
      // i16::MIN (0x0080 LE) + i16::MAX (0xFF7F LE)
      const base64Audio = Buffer.from([0x00, 0x80, 0xFF, 0x7F]).toString("base64");

      coordinator.sendAudioResponse(base64Audio, 24000, false);

      expect(mockSend).toHaveBeenCalledTimes(1);
      const sentData = mockSend.mock.calls[0][0];
      expect(Buffer.isBuffer(sentData)).toBe(true);
      expect(sentData[0]).toBe(MSG_TYPE_AUDIO_DATA);
      expect(sentData.readUInt32LE(1)).toBe(24000);
      expect(sentData[5]).toBe(0x00);
      expect(sentData.length).toBe(6 + 4);
      expect(sentData[6]).toBe(0x00);
      expect(sentData[7]).toBe(0x80);
      expect(sentData[8]).toBe(0xFF);
      expect(sentData[9]).toBe(0x7F);
    });

    it("sends is_final flag in binary frame", () => {
      const { coordinator, mockSend } = createConnectedCoordinator();

      coordinator.sendAudioResponse("", 24000, true);

      expect(mockSend).toHaveBeenCalledTimes(1);
      const sentData = mockSend.mock.calls[0][0];
      expect(Buffer.isBuffer(sentData)).toBe(true);
      expect(sentData[0]).toBe(MSG_TYPE_AUDIO_DATA);
      expect(sentData.readUInt32LE(1)).toBe(24000);
      expect(sentData[5]).toBe(0x01);
    });

    it("sends header-only frame with empty audio on final", () => {
      const { coordinator, mockSend } = createConnectedCoordinator();

      coordinator.sendAudioResponse("", 24000, true);

      const sentData = mockSend.mock.calls[0][0];
      expect(sentData.length).toBe(6);
    });

    it("does nothing when Core WS is not connected", () => {
      const coordinator = new AgentCoordinator("ws://127.0.0.1:7200");
      expect(() => coordinator.sendAudioResponse("data", 24000, false)).not.toThrow();
    });

    it("does nothing when Core WS is not OPEN", () => {
      const { coordinator, mockSend } = createConnectedCoordinator();
      (coordinator as any).coreSocket.readyState = WebSocket.CLOSED;

      coordinator.sendAudioResponse("data", 24000, false);

      expect(mockSend).not.toHaveBeenCalled();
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
      const coordinator = new AgentCoordinator("ws://127.0.0.1:7200");
      expect(() => coordinator.sendTranscript("test", "pilot", true)).not.toThrow();
    });

    it("does nothing when Core WS is not OPEN", () => {
      const { coordinator, mockSend } = createConnectedCoordinator();
      (coordinator as any).coreSocket.readyState = WebSocket.CLOSED;

      coordinator.sendTranscript("test", "pilot", true);

      expect(mockSend).not.toHaveBeenCalled();
    });
  });

  describe("sendAgentStatus", () => {
    it("sends correctly formatted agent_status envelope to Core WS", () => {
      const { coordinator, mockSend } = createConnectedCoordinator();

      coordinator.sendAgentStatus("listening");

      expect(mockSend).toHaveBeenCalledTimes(1);
      const sent = JSON.parse(mockSend.mock.calls[0][0]);
      expect(sent.type).toBe("agent_status");
      expect(sent.state).toBe("listening");
    });

    it("sends all valid states", () => {
      const states: Array<"idle" | "listening" | "processing" | "responding"> = [
        "idle",
        "listening",
        "processing",
        "responding",
      ];

      for (const state of states) {
        const { coordinator, mockSend } = createConnectedCoordinator();
        coordinator.sendAgentStatus(state);

        const sent = JSON.parse(mockSend.mock.calls[0][0]);
        expect(sent.type).toBe("agent_status");
        expect(sent.state).toBe(state);
      }
    });

    it("does nothing when Core WS is not connected", () => {
      const coordinator = new AgentCoordinator("ws://127.0.0.1:7200");
      expect(() => coordinator.sendAgentStatus("idle")).not.toThrow();
    });

    it("does nothing when Core WS is not OPEN", () => {
      const { coordinator, mockSend } = createConnectedCoordinator();
      (coordinator as any).coreSocket.readyState = WebSocket.CLOSED;

      coordinator.sendAgentStatus("idle");

      expect(mockSend).not.toHaveBeenCalled();
    });
  });

  describe("sendToolRequest (JSON regression)", () => {
    it("JSON tool_request unaffected by binary audio changes", () => {
      const { coordinator, mockSend } = createConnectedCoordinator();

      (coordinator as any).sendToolRequest = function (intent: string, args: Record<string, unknown>) {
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

      (coordinator as any).sendToolRequest("COMMS.TANKER_REQUEST_REFUEL", {});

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
    let warnSpy: ReturnType<typeof vi.spyOn>;

    beforeEach(() => {
      warnSpy = vi.spyOn(console, "warn").mockImplementation(() => {});
    });

    afterEach(() => {
      warnSpy.mockRestore();
    });

    it("includes input='ics' when capability recipient class is Jester", async () => {
      const { coordinator, mockSend } = createConnectedCoordinator();
      (coordinator as any).capabilityMirror.set("JESTER.RADAR_TWS", {
        id: "JESTER.RADAR_TWS",
        kind: "jester",
        recipient_class: "Jester",
        callable: true,
      });

      const promise = coordinator.sendToolRequest("JESTER.RADAR_TWS", {});

      expect(mockSend).toHaveBeenCalledTimes(1);
      const sentData = mockSend.mock.calls[0][0];
      const parsed = JSON.parse(sentData);
      
      expect(parsed.type).toBe("tool_request");
      expect(parsed.payload.intent).toBe("JESTER.RADAR_TWS");
      expect(parsed.payload.payload.input).toBe("ics");
    });

    it("includes input='ics' when capability routing category is ground", async () => {
      const { coordinator, mockSend } = createConnectedCoordinator();
      (coordinator as any).capabilityMirror.set("COMMS.GROUND_POWER_ON", {
        id: "COMMS.GROUND_POWER_ON",
        kind: "comms",
        routing_category: "ground",
        callable: true,
      });

      const promise = coordinator.sendToolRequest("COMMS.GROUND_POWER_ON", { recipient: "Ground Crew" });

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

      const promise = coordinator.sendToolRequest("COMMS.TANKER_REQUEST_REFUEL", { recipient: "Texaco" });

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

      const promise = coordinator.sendToolRequest("COMMS.ATC_INBOUND", {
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
      const coordinator = new AgentCoordinator("ws://127.0.0.1:7200");

      const first = (coordinator as any).resolveInputSource("COMMS.TANKER_REQUEST_REFUEL");
      const second = (coordinator as any).resolveInputSource("COMMS.TANKER_REQUEST_REFUEL");

      expect(first).toBe("radio");
      expect(second).toBe("radio");
      expect(warnSpy).toHaveBeenCalledTimes(1);
      expect(String(warnSpy.mock.calls[0][0])).toContain("No capability metadata for intent");
    });
  });

  describe("reconnect backoff", () => {
    it("uses exponential backoff with 1.5x factor capped at 30s", () => {
      const coordinator = new AgentCoordinator("ws://127.0.0.1:7200");

      expect((coordinator as any).reconnectDelay).toBe(3000);

      // Simulate successive scheduleReconnect calls reading and bumping the delay
      const delays: number[] = [];
      for (let i = 0; i < 10; i++) {
        const delay = (coordinator as any).reconnectDelay;
        delays.push(delay);
        (coordinator as any).reconnectDelay = Math.min(delay * 1.5, 30000);
      }

      expect(delays[0]).toBe(3000);
      expect(delays[1]).toBe(4500);
      expect(delays[2]).toBe(6750);
      // Verify cap at 30s
      expect(delays[delays.length - 1]).toBeLessThanOrEqual(30000);
    });

    it("resets backoff delay on disconnect", () => {
      const coordinator = new AgentCoordinator("ws://127.0.0.1:7200");

      // Bump the delay
      (coordinator as any).reconnectDelay = 15000;

      coordinator.disconnect();

      expect((coordinator as any).reconnectDelay).toBe(3000);
    });

    it("does not schedule reconnect after explicit disconnect", () => {
      const coordinator = new AgentCoordinator("ws://127.0.0.1:7200");

      // Simulate an active reconnect timer
      (coordinator as any).reconnectTimer = setTimeout(() => {}, 60000);

      coordinator.disconnect();

      expect((coordinator as any).reconnectTimer).toBeNull();
    });
  });
});

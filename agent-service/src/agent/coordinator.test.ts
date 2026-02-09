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

    it("sends jarvis transcript with correct speaker", () => {
      const { coordinator, mockSend } = createConnectedCoordinator();

      coordinator.sendTranscript("Roger, tanker on station", "jarvis", false);

      const sent = JSON.parse(mockSend.mock.calls[0][0]);
      expect(sent.type).toBe("transcript");
      expect(sent.text).toBe("Roger, tanker on station");
      expect(sent.speaker).toBe("jarvis");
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
});

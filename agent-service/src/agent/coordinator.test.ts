import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import WebSocket from "ws";
import { AgentCoordinator } from "./coordinator";
import { CONTRACT_VERSION } from "../contracts/index";

vi.mock("ws", () => {
  const MockWebSocket = vi.fn();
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
  mockWs.readyState = WebSocket.OPEN;
  const mockSend = vi.fn();
  mockWs.send = mockSend;

  (coordinator as any).coreSocket = mockWs;

  return { coordinator, mockSend };
}

describe("AgentCoordinator", () => {
  describe("sendAudioResponse", () => {
    it("sends correctly formatted audio_response envelope to Core WS", () => {
      const { coordinator, mockSend } = createConnectedCoordinator();

      coordinator.sendAudioResponse("SGVsbG8=", 24000, false);

      expect(mockSend).toHaveBeenCalledTimes(1);
      const sent = JSON.parse(mockSend.mock.calls[0][0]);
      expect(sent.type).toBe("audio_response");
      expect(sent.audio).toBe("SGVsbG8=");
      expect(sent.sample_rate).toBe(24000);
      expect(sent.is_final).toBe(false);
    });

    it("sends final audio_response with isFinal true", () => {
      const { coordinator, mockSend } = createConnectedCoordinator();

      coordinator.sendAudioResponse("", 24000, true);

      expect(mockSend).toHaveBeenCalledTimes(1);
      const sent = JSON.parse(mockSend.mock.calls[0][0]);
      expect(sent.type).toBe("audio_response");
      expect(sent.audio).toBe("");
      expect(sent.is_final).toBe(true);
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
});

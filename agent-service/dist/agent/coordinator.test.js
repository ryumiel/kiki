"use strict";
var __importDefault = (this && this.__importDefault) || function (mod) {
    return (mod && mod.__esModule) ? mod : { "default": mod };
};
Object.defineProperty(exports, "__esModule", { value: true });
const vitest_1 = require("vitest");
const ws_1 = __importDefault(require("ws"));
const coordinator_1 = require("./coordinator");
vitest_1.vi.mock("ws", () => {
    const MockWebSocket = vitest_1.vi.fn();
    MockWebSocket.OPEN = 1;
    MockWebSocket.CLOSED = 3;
    MockWebSocket.prototype.readyState = 1;
    MockWebSocket.prototype.send = vitest_1.vi.fn();
    MockWebSocket.prototype.close = vitest_1.vi.fn();
    MockWebSocket.prototype.on = vitest_1.vi.fn();
    return { default: MockWebSocket };
});
function createConnectedCoordinator() {
    const coordinator = new coordinator_1.AgentCoordinator("ws://127.0.0.1:7200");
    const mockWs = new ws_1.default("ws://fake");
    mockWs.readyState = ws_1.default.OPEN;
    const mockSend = vitest_1.vi.fn();
    mockWs.send = mockSend;
    coordinator.coreSocket = mockWs;
    return { coordinator, mockSend };
}
(0, vitest_1.describe)("AgentCoordinator", () => {
    (0, vitest_1.describe)("sendAudioResponse", () => {
        (0, vitest_1.it)("sends correctly formatted audio_response envelope to Core WS", () => {
            const { coordinator, mockSend } = createConnectedCoordinator();
            coordinator.sendAudioResponse("SGVsbG8=", 24000, false);
            (0, vitest_1.expect)(mockSend).toHaveBeenCalledTimes(1);
            const sent = JSON.parse(mockSend.mock.calls[0][0]);
            (0, vitest_1.expect)(sent.type).toBe("audio_response");
            (0, vitest_1.expect)(sent.audio).toBe("SGVsbG8=");
            (0, vitest_1.expect)(sent.sampleRate).toBe(24000);
            (0, vitest_1.expect)(sent.isFinal).toBe(false);
        });
        (0, vitest_1.it)("sends final audio_response with isFinal true", () => {
            const { coordinator, mockSend } = createConnectedCoordinator();
            coordinator.sendAudioResponse("", 24000, true);
            (0, vitest_1.expect)(mockSend).toHaveBeenCalledTimes(1);
            const sent = JSON.parse(mockSend.mock.calls[0][0]);
            (0, vitest_1.expect)(sent.type).toBe("audio_response");
            (0, vitest_1.expect)(sent.audio).toBe("");
            (0, vitest_1.expect)(sent.isFinal).toBe(true);
        });
        (0, vitest_1.it)("does nothing when Core WS is not connected", () => {
            const coordinator = new coordinator_1.AgentCoordinator("ws://127.0.0.1:7200");
            (0, vitest_1.expect)(() => coordinator.sendAudioResponse("data", 24000, false)).not.toThrow();
        });
        (0, vitest_1.it)("does nothing when Core WS is not OPEN", () => {
            const { coordinator, mockSend } = createConnectedCoordinator();
            coordinator.coreSocket.readyState = ws_1.default.CLOSED;
            coordinator.sendAudioResponse("data", 24000, false);
            (0, vitest_1.expect)(mockSend).not.toHaveBeenCalled();
        });
    });
    (0, vitest_1.describe)("sendTranscript", () => {
        (0, vitest_1.it)("sends correctly formatted transcript envelope to Core WS", () => {
            const { coordinator, mockSend } = createConnectedCoordinator();
            coordinator.sendTranscript("Hello world", "pilot", true);
            (0, vitest_1.expect)(mockSend).toHaveBeenCalledTimes(1);
            const sent = JSON.parse(mockSend.mock.calls[0][0]);
            (0, vitest_1.expect)(sent.type).toBe("transcript");
            (0, vitest_1.expect)(sent.text).toBe("Hello world");
            (0, vitest_1.expect)(sent.speaker).toBe("pilot");
            (0, vitest_1.expect)(sent.isFinal).toBe(true);
        });
        (0, vitest_1.it)("sends jarvis transcript with correct speaker", () => {
            const { coordinator, mockSend } = createConnectedCoordinator();
            coordinator.sendTranscript("Roger, tanker on station", "jarvis", false);
            const sent = JSON.parse(mockSend.mock.calls[0][0]);
            (0, vitest_1.expect)(sent.type).toBe("transcript");
            (0, vitest_1.expect)(sent.text).toBe("Roger, tanker on station");
            (0, vitest_1.expect)(sent.speaker).toBe("jarvis");
            (0, vitest_1.expect)(sent.isFinal).toBe(false);
        });
        (0, vitest_1.it)("does nothing when Core WS is not connected", () => {
            const coordinator = new coordinator_1.AgentCoordinator("ws://127.0.0.1:7200");
            (0, vitest_1.expect)(() => coordinator.sendTranscript("test", "pilot", true)).not.toThrow();
        });
        (0, vitest_1.it)("does nothing when Core WS is not OPEN", () => {
            const { coordinator, mockSend } = createConnectedCoordinator();
            coordinator.coreSocket.readyState = ws_1.default.CLOSED;
            coordinator.sendTranscript("test", "pilot", true);
            (0, vitest_1.expect)(mockSend).not.toHaveBeenCalled();
        });
    });
});

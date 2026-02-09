"use strict";
var __importDefault = (this && this.__importDefault) || function (mod) {
    return (mod && mod.__esModule) ? mod : { "default": mod };
};
Object.defineProperty(exports, "__esModule", { value: true });
const ws_1 = __importDefault(require("ws"));
const xai_realtime_1 = require("../livekit/xai-realtime");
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
function createConnectedClient() {
    const client = new xai_realtime_1.XaiRealtimeClient({
        apiKey: "test-key",
        model: "grok-2-realtime",
        voice: "Sal",
    });
    const mockWs = new ws_1.default("wss://fake");
    mockWs.readyState = ws_1.default.OPEN;
    const mockSend = vi.fn();
    mockWs.send = mockSend;
    client.ws = mockWs;
    client.state = "connected";
    return { client, mockSend };
}
describe("XaiRealtimeClient response lifecycle", () => {
    it("starts with isResponding false", () => {
        const { client } = createConnectedClient();
        expect(client.getIsResponding()).toBe(false);
    });
    it("sets isResponding true after commitAndRespond", () => {
        const { client } = createConnectedClient();
        client.commitAndRespond();
        expect(client.getIsResponding()).toBe(true);
    });
    it("clears isResponding on response.done", () => {
        const { client } = createConnectedClient();
        client.commitAndRespond();
        expect(client.getIsResponding()).toBe(true);
        client.handleMessage(JSON.stringify({
            type: "response.done",
        }));
        expect(client.getIsResponding()).toBe(false);
    });
    it("queues commit while responding", () => {
        const { client, mockSend } = createConnectedClient();
        client.isResponding = true;
        client.commitAndRespond();
        expect(client.pendingCommit).toBe(true);
        expect(mockSend).not.toHaveBeenCalled();
    });
    it("flushes pending commit on response.done", () => {
        const { client, mockSend } = createConnectedClient();
        client.isResponding = true;
        client.pendingCommit = true;
        client.handleMessage(JSON.stringify({
            type: "response.done",
        }));
        expect(client.pendingCommit).toBe(false);
        expect(client.getIsResponding()).toBe(true);
        expect(mockSend).toHaveBeenCalledTimes(2);
        const commit = JSON.parse(mockSend.mock.calls[0][0]);
        expect(commit.type).toBe("input_audio_buffer.commit");
        const responseCreate = JSON.parse(mockSend.mock.calls[1][0]);
        expect(responseCreate.type).toBe("response.create");
    });
});

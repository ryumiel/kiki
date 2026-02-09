"use strict";
var __importDefault = (this && this.__importDefault) || function (mod) {
    return (mod && mod.__esModule) ? mod : { "default": mod };
};
Object.defineProperty(exports, "__esModule", { value: true });
const vitest_1 = require("vitest");
const ws_1 = __importDefault(require("ws"));
const xai_realtime_1 = require("./xai-realtime");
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
function createConnectedClient() {
    const client = new xai_realtime_1.XaiRealtimeClient({
        apiKey: "test-key",
        model: "grok-2-realtime",
        voice: "Sal",
    });
    const mockWs = new ws_1.default("wss://fake");
    mockWs.readyState = ws_1.default.OPEN;
    const mockSend = vitest_1.vi.fn();
    mockWs.send = mockSend;
    client.ws = mockWs;
    client.state = "connected";
    return { client, mockSend, mockWs };
}
(0, vitest_1.describe)("XaiRealtimeClient", () => {
    (0, vitest_1.describe)("session config", () => {
        (0, vitest_1.it)("sends xAI-native session.update with audio format", () => {
            const { client, mockSend } = createConnectedClient();
            client.sendSessionConfig();
            (0, vitest_1.expect)(mockSend).toHaveBeenCalledTimes(1);
            const sent = JSON.parse(mockSend.mock.calls[0][0]);
            (0, vitest_1.expect)(sent.type).toBe("session.update");
            (0, vitest_1.expect)(sent.session.model).toBe("grok-2-realtime");
            (0, vitest_1.expect)(sent.session.voice).toBe("Sal");
            (0, vitest_1.expect)(sent.session.audio).toEqual({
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
            (0, vitest_1.expect)(sent.session.turn_detection).toEqual({ type: null });
            (0, vitest_1.expect)(sent.session.tools).toBeDefined();
            (0, vitest_1.expect)(Array.isArray(sent.session.tools)).toBe(true);
        });
        (0, vitest_1.it)("does NOT send OpenAI-specific fields (modalities, input_audio_format, output_audio_format)", () => {
            const { client, mockSend } = createConnectedClient();
            client.sendSessionConfig();
            const sent = JSON.parse(mockSend.mock.calls[0][0]);
            (0, vitest_1.expect)(sent.session.modalities).toBeUndefined();
            (0, vitest_1.expect)(sent.session.input_audio_format).toBeUndefined();
            (0, vitest_1.expect)(sent.session.output_audio_format).toBeUndefined();
        });
    });
    (0, vitest_1.describe)("event handlers", () => {
        (0, vitest_1.it)("routes response.output_audio.delta to audioCallback", () => {
            const { client } = createConnectedClient();
            const audioCallback = vitest_1.vi.fn();
            client.onAudio(audioCallback);
            client.handleMessage(JSON.stringify({
                type: "response.output_audio.delta",
                delta: "SGVsbG8=",
            }));
            (0, vitest_1.expect)(audioCallback).toHaveBeenCalledWith("SGVsbG8=");
        });
        (0, vitest_1.it)("routes response.output_audio.done to audioDoneCallback", () => {
            const { client } = createConnectedClient();
            const audioDoneCallback = vitest_1.vi.fn();
            client.onAudioDone(audioDoneCallback);
            client.handleMessage(JSON.stringify({
                type: "response.output_audio.done",
            }));
            (0, vitest_1.expect)(audioDoneCallback).toHaveBeenCalled();
        });
        (0, vitest_1.it)("routes response.output_audio_transcript.delta to responseTextCallback", () => {
            const { client } = createConnectedClient();
            const responseTextCallback = vitest_1.vi.fn();
            client.onResponseText(responseTextCallback);
            client.handleMessage(JSON.stringify({
                type: "response.output_audio_transcript.delta",
                delta: "Hello",
            }));
            (0, vitest_1.expect)(responseTextCallback).toHaveBeenCalledWith("Hello", false);
        });
        (0, vitest_1.it)("routes response.output_audio_transcript.done to responseTextCallback with isFinal", () => {
            const { client } = createConnectedClient();
            const responseTextCallback = vitest_1.vi.fn();
            client.onResponseText(responseTextCallback);
            client.handleMessage(JSON.stringify({
                type: "response.output_audio_transcript.done",
                text: "Hello world",
            }));
            (0, vitest_1.expect)(responseTextCallback).toHaveBeenCalledWith("Hello world", true);
        });
        (0, vitest_1.it)("handles conversation.item.input_audio_transcription.completed", () => {
            const { client } = createConnectedClient();
            const transcriptCallback = vitest_1.vi.fn();
            client.onTranscript(transcriptCallback);
            client.handleMessage(JSON.stringify({
                type: "conversation.item.input_audio_transcription.completed",
                transcript: "Tanker request refuel",
            }));
            (0, vitest_1.expect)(transcriptCallback).toHaveBeenCalledWith("Tanker request refuel", true);
        });
    });
    (0, vitest_1.describe)("updateChannelContext", () => {
        (0, vitest_1.it)("sends only instructions in session.update (shallow merge safe)", () => {
            const { client, mockSend } = createConnectedClient();
            client.updateChannelContext({
                channel: "TOWER",
                frequency_mhz: 251.0,
                callsign: "Sniper 3-1",
            });
            (0, vitest_1.expect)(mockSend).toHaveBeenCalledTimes(1);
            const sent = JSON.parse(mockSend.mock.calls[0][0]);
            (0, vitest_1.expect)(sent.type).toBe("session.update");
            (0, vitest_1.expect)(sent.session.instructions).toBeDefined();
            (0, vitest_1.expect)(typeof sent.session.instructions).toBe("string");
            (0, vitest_1.expect)(sent.session.audio).toBeUndefined();
            (0, vitest_1.expect)(sent.session.turn_detection).toBeUndefined();
            (0, vitest_1.expect)(sent.session.voice).toBeUndefined();
            (0, vitest_1.expect)(sent.session.tools).toBeUndefined();
        });
        (0, vitest_1.it)("includes channel context in instructions", () => {
            const { client, mockSend } = createConnectedClient();
            client.updateChannelContext({
                channel: "AWACS",
                frequency_mhz: 251.0,
                callsign: "Sniper 3-1",
            });
            const sent = JSON.parse(mockSend.mock.calls[0][0]);
            (0, vitest_1.expect)(sent.session.instructions).toContain("AWACS");
            (0, vitest_1.expect)(sent.session.instructions).toContain("251");
        });
        (0, vitest_1.it)("resets to default instructions when channelContext is null", () => {
            const { client, mockSend } = createConnectedClient();
            client.updateChannelContext(null);
            const sent = JSON.parse(mockSend.mock.calls[0][0]);
            (0, vitest_1.expect)(sent.session.instructions).toContain("naval aviation voice assistant");
            (0, vitest_1.expect)(sent.session.instructions).not.toContain("AWACS");
        });
    });
    (0, vitest_1.describe)("audio operations", () => {
        (0, vitest_1.it)("sends input_audio_buffer.append with base64 audio", () => {
            const { client, mockSend } = createConnectedClient();
            client.sendAudio("SGVsbG8gd29ybGQ=");
            (0, vitest_1.expect)(mockSend).toHaveBeenCalledTimes(1);
            const sent = JSON.parse(mockSend.mock.calls[0][0]);
            (0, vitest_1.expect)(sent.type).toBe("input_audio_buffer.append");
            (0, vitest_1.expect)(sent.audio).toBe("SGVsbG8gd29ybGQ=");
        });
        (0, vitest_1.it)("sends input_audio_buffer.commit", () => {
            const { client, mockSend } = createConnectedClient();
            client.commitAudio();
            (0, vitest_1.expect)(mockSend).toHaveBeenCalledTimes(1);
            const sent = JSON.parse(mockSend.mock.calls[0][0]);
            (0, vitest_1.expect)(sent.type).toBe("input_audio_buffer.commit");
        });
        (0, vitest_1.it)("commitAndRespond sends input_audio_buffer.commit then response.create in order", () => {
            const { client, mockSend } = createConnectedClient();
            client.commitAndRespond();
            (0, vitest_1.expect)(mockSend).toHaveBeenCalledTimes(2);
            const commit = JSON.parse(mockSend.mock.calls[0][0]);
            (0, vitest_1.expect)(commit.type).toBe("input_audio_buffer.commit");
            const responseCreate = JSON.parse(mockSend.mock.calls[1][0]);
            (0, vitest_1.expect)(responseCreate.type).toBe("response.create");
        });
    });
    (0, vitest_1.describe)("function calls", () => {
        (0, vitest_1.it)("handles response.function_call_arguments.done and sends result", async () => {
            const { client, mockSend } = createConnectedClient();
            const functionCallCallback = vitest_1.vi
                .fn()
                .mockResolvedValue("Function executed successfully");
            client.onFunctionCall(functionCallCallback);
            client.handleMessage(JSON.stringify({
                type: "response.function_call_arguments.done",
                name: "execute_comm",
                call_id: "call_123",
                arguments: JSON.stringify({ intent: "COMMS.TANKER_REQUEST_REFUEL" }),
            }));
            await new Promise((resolve) => setTimeout(resolve, 10));
            (0, vitest_1.expect)(functionCallCallback).toHaveBeenCalledWith("execute_comm", { intent: "COMMS.TANKER_REQUEST_REFUEL" }, "call_123");
            (0, vitest_1.expect)(mockSend).toHaveBeenCalledTimes(2);
            const createItem = JSON.parse(mockSend.mock.calls[0][0]);
            (0, vitest_1.expect)(createItem.type).toBe("conversation.item.create");
            (0, vitest_1.expect)(createItem.item.type).toBe("function_call_output");
            (0, vitest_1.expect)(createItem.item.call_id).toBe("call_123");
            (0, vitest_1.expect)(createItem.item.output).toBe("Function executed successfully");
            const responseCreate = JSON.parse(mockSend.mock.calls[1][0]);
            (0, vitest_1.expect)(responseCreate.type).toBe("response.create");
        });
    });
});

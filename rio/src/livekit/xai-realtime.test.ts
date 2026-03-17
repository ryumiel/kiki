import { describe, expect, it, vi } from "vitest";
import WebSocket from "ws";
import { XaiRealtimeClient } from "./xai-realtime";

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
type XaiRealtimeInternals = {
  ws: MockSocket | null;
  state: "connected";
  sendSessionConfig(): void;
  handleMessage(data: string): void;
};

function asInternals(client: XaiRealtimeClient): XaiRealtimeInternals {
  return client as unknown as XaiRealtimeInternals;
}

function createConnectedClient(): {
  client: XaiRealtimeClient;
  mockSend: ReturnType<typeof vi.fn>;
  mockWs: MockSocket;
} {
  const client = new XaiRealtimeClient({
    apiKey: "test-key",
    model: "grok-2-realtime",
    voice: "Sal",
  });

  const mockWs = new WebSocket("wss://fake") as MockSocket;
  mockWs.readyState = WebSocket.OPEN;
  const mockSend = vi.fn();
  mockWs.send = mockSend;

  const internals = asInternals(client);
  internals.ws = mockWs;
  internals.state = "connected";

  return { client, mockSend, mockWs };
}

describe("XaiRealtimeClient", () => {
  describe("session config", () => {
    it("sends xAI-native session.update with audio format", () => {
      const { client, mockSend } = createConnectedClient();

      asInternals(client).sendSessionConfig();

      expect(mockSend).toHaveBeenCalledTimes(1);
      const sent = JSON.parse(mockSend.mock.calls[0][0]);

      expect(sent.type).toBe("session.update");
      expect(sent.session.model).toBe("grok-2-realtime");
      expect(sent.session.voice).toBe("Sal");
      expect(sent.session.audio).toEqual({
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
      expect(sent.session.turn_detection).toEqual({ type: null });
      expect(sent.session.tools).toBeDefined();
      expect(Array.isArray(sent.session.tools)).toBe(true);
    });

    it("does NOT send OpenAI-specific fields (modalities, input_audio_format, output_audio_format)", () => {
      const { client, mockSend } = createConnectedClient();

      asInternals(client).sendSessionConfig();

      const sent = JSON.parse(mockSend.mock.calls[0][0]);

      expect(sent.session.modalities).toBeUndefined();
      expect(sent.session.input_audio_format).toBeUndefined();
      expect(sent.session.output_audio_format).toBeUndefined();
    });

    it("uses model + voice overrides when provided", () => {
      const client = new XaiRealtimeClient({
        apiKey: "test-key",
        model: "grok-2-realtime",
        voice: "Ara",
      });

      const mockWs = new WebSocket("wss://fake") as MockSocket;
      mockWs.readyState = WebSocket.OPEN;
      const mockSend = vi.fn();
      mockWs.send = mockSend;

      const internals = asInternals(client);
      internals.ws = mockWs;
      internals.state = "connected";

      internals.sendSessionConfig();

      const sent = JSON.parse(mockSend.mock.calls[0][0]);
      expect(sent.type).toBe("session.update");
      expect(sent.session.model).toBe("grok-2-realtime");
      expect(sent.session.voice).toBe("Ara");
    });
  });

  describe("event handlers", () => {
    it("routes response.output_audio.delta to audioCallback", () => {
      const { client } = createConnectedClient();
      const audioCallback = vi.fn();
      client.onAudio(audioCallback);

      asInternals(client).handleMessage(
        JSON.stringify({
          type: "response.output_audio.delta",
          delta: "SGVsbG8=",
        }),
      );

      expect(audioCallback).toHaveBeenCalledWith("SGVsbG8=");
    });

    it("routes response.output_audio.done to audioDoneCallback", () => {
      const { client } = createConnectedClient();
      const audioDoneCallback = vi.fn();
      client.onAudioDone(audioDoneCallback);

      asInternals(client).handleMessage(
        JSON.stringify({
          type: "response.output_audio.done",
        }),
      );

      expect(audioDoneCallback).toHaveBeenCalled();
    });

    it("routes response.output_audio_transcript.delta to responseTextCallback", () => {
      const { client } = createConnectedClient();
      const responseTextCallback = vi.fn();
      client.onResponseText(responseTextCallback);

      asInternals(client).handleMessage(
        JSON.stringify({
          type: "response.output_audio_transcript.delta",
          delta: "Hello",
        }),
      );

      expect(responseTextCallback).toHaveBeenCalledWith("Hello", false);
    });

    it("routes response.output_audio_transcript.done to responseTextCallback with isFinal", () => {
      const { client } = createConnectedClient();
      const responseTextCallback = vi.fn();
      client.onResponseText(responseTextCallback);

      asInternals(client).handleMessage(
        JSON.stringify({
          type: "response.output_audio_transcript.done",
          text: "Hello world",
        }),
      );

      expect(responseTextCallback).toHaveBeenCalledWith("Hello world", true);
    });

    it("handles response.output_audio_transcript.done with undefined text (xAI omits field)", () => {
      const { client } = createConnectedClient();
      const responseTextCallback = vi.fn();
      client.onResponseText(responseTextCallback);

      asInternals(client).handleMessage(
        JSON.stringify({
          type: "response.output_audio_transcript.done",
        }),
      );

      expect(responseTextCallback).toHaveBeenCalledWith("", true);
    });

    it("handles conversation.item.input_audio_transcription.completed with undefined transcript", () => {
      const { client } = createConnectedClient();
      const transcriptCallback = vi.fn();
      client.onTranscript(transcriptCallback);

      asInternals(client).handleMessage(
        JSON.stringify({
          type: "conversation.item.input_audio_transcription.completed",
        }),
      );

      expect(transcriptCallback).toHaveBeenCalledWith("", true);
    });

    it("handles conversation.item.input_audio_transcription.completed", () => {
      const { client } = createConnectedClient();
      const transcriptCallback = vi.fn();
      client.onTranscript(transcriptCallback);

      asInternals(client).handleMessage(
        JSON.stringify({
          type: "conversation.item.input_audio_transcription.completed",
          transcript: "Tanker request refuel",
        }),
      );

      expect(transcriptCallback).toHaveBeenCalledWith(
        "Tanker request refuel",
        true,
      );
    });
  });

  describe("updateChannelContext", () => {
    it("sends only instructions in session.update (shallow merge safe)", () => {
      const { client, mockSend } = createConnectedClient();

      client.updateChannelContext({
        channel: "TX1",
        radio_name: "UHF1",
        frequency_mhz: 251.0,
        recipient: "Tower",
        recipient_type: "Radio",
        recipient_category: null,
      });

      expect(mockSend).toHaveBeenCalledTimes(1);
      const sent = JSON.parse(mockSend.mock.calls[0][0]);

      expect(sent.type).toBe("session.update");
      expect(sent.session.instructions).toBeDefined();
      expect(typeof sent.session.instructions).toBe("string");

      expect(sent.session.audio).toBeUndefined();
      expect(sent.session.turn_detection).toBeUndefined();
      expect(sent.session.voice).toBeUndefined();
      expect(sent.session.tools).toBeUndefined();
    });

    it("includes channel context in instructions", () => {
      const { client, mockSend } = createConnectedClient();

      client.updateChannelContext({
        channel: "TX2",
        radio_name: "UHF2",
        frequency_mhz: 251.0,
        recipient: "AWACS",
        recipient_type: "Radio",
        recipient_category: null,
      });

      const sent = JSON.parse(mockSend.mock.calls[0][0]);
      expect(sent.session.instructions).toContain("AWACS");
      expect(sent.session.instructions).toContain("251");
    });

    it("resets to default instructions when channelContext is null", () => {
      const { client, mockSend } = createConnectedClient();

      client.updateChannelContext(null);

      const sent = JSON.parse(mockSend.mock.calls[0][0]);
      expect(sent.session.instructions).toContain(
        "naval aviation voice assistant",
      );
      expect(sent.session.instructions).not.toContain("AWACS");
    });
  });

  describe("audio operations", () => {
    it("sends input_audio_buffer.append with base64 audio", () => {
      const { client, mockSend } = createConnectedClient();

      client.sendAudio("SGVsbG8gd29ybGQ=");

      expect(mockSend).toHaveBeenCalledTimes(1);
      const sent = JSON.parse(mockSend.mock.calls[0][0]);

      expect(sent.type).toBe("input_audio_buffer.append");
      expect(sent.audio).toBe("SGVsbG8gd29ybGQ=");
    });

    it("sends input_audio_buffer.commit", () => {
      const { client, mockSend } = createConnectedClient();

      client.commitAudio();

      expect(mockSend).toHaveBeenCalledTimes(1);
      const sent = JSON.parse(mockSend.mock.calls[0][0]);

      expect(sent.type).toBe("input_audio_buffer.commit");
    });

    it("commitAndRespond sends input_audio_buffer.commit then response.create in order", () => {
      const { client, mockSend } = createConnectedClient();

      client.commitAndRespond();

      expect(mockSend).toHaveBeenCalledTimes(2);

      const commit = JSON.parse(mockSend.mock.calls[0][0]);
      expect(commit.type).toBe("input_audio_buffer.commit");

      const responseCreate = JSON.parse(mockSend.mock.calls[1][0]);
      expect(responseCreate.type).toBe("response.create");
    });
  });

  describe("function calls", () => {
    it("handles response.function_call_arguments.done and sends result", async () => {
      const { client, mockSend } = createConnectedClient();
      const functionCallCallback = vi
        .fn()
        .mockResolvedValue("Function executed successfully");
      client.onFunctionCall(functionCallCallback);

      asInternals(client).handleMessage(
        JSON.stringify({
          type: "response.function_call_arguments.done",
          name: "execute_comm",
          call_id: "call_123",
          arguments: JSON.stringify({ intent: "COMMS.TANKER_REQUEST_REFUEL" }),
        }),
      );

      await new Promise((resolve) => setTimeout(resolve, 10));

      expect(functionCallCallback).toHaveBeenCalledWith(
        "execute_comm",
        { intent: "COMMS.TANKER_REQUEST_REFUEL" },
        "call_123",
      );

      expect(mockSend).toHaveBeenCalledTimes(2);
      const createItem = JSON.parse(mockSend.mock.calls[0][0]);
      expect(createItem.type).toBe("conversation.item.create");
      expect(createItem.item.type).toBe("function_call_output");
      expect(createItem.item.call_id).toBe("call_123");
      expect(createItem.item.output).toBe("Function executed successfully");

      const responseCreate = JSON.parse(mockSend.mock.calls[1][0]);
      expect(responseCreate.type).toBe("response.create");
    });
  });
});

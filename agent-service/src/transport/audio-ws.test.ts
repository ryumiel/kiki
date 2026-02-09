import { describe, it, expect, vi, beforeEach } from "vitest";

type ConnectionHandler = (socket: { on: (event: string, handler: (data: Buffer) => void) => void }) => void;

const mockState: {
  connectionHandler: ConnectionHandler | null;
  serverOptions: { port: number } | null;
} = {
  connectionHandler: null,
  serverOptions: null,
};

vi.mock("ws", () => {
  function MockWebSocketServer(this: { on?: ConnectionHandler }, options: { port: number }) {
    mockState.serverOptions = options;
    this.on = (event: string, handler: ConnectionHandler): void => {
      if (event === "connection") {
        mockState.connectionHandler = handler;
      }
    };
  }

  return { WebSocketServer: MockWebSocketServer };
});

describe("audio-ws", () => {
  beforeEach(() => {
    mockState.connectionHandler = null;
    mockState.serverOptions = null;
    vi.resetModules();
  });

  it("starts server on provided port", async () => {
    const { startAudioServer } = await import("./audio-ws");

    startAudioServer({ port: 8080 });

    expect(mockState.serverOptions).toEqual({ port: 8080 });
    expect(mockState.connectionHandler).toBeTypeOf("function");
  });

   it("logs receipt for audio chunks", async () => {
     const logSpy = vi.spyOn(console, "log").mockImplementation(() => undefined);
     const { startAudioServer } = await import("./audio-ws");

     startAudioServer({ port: 8080 });

     const messageHandlers: Record<string, (data: Buffer) => void> = {};
     const socket = {
       on: (event: string, handler: (data: Buffer) => void) => {
         messageHandlers[event] = handler;
       },
     };

     mockState.connectionHandler?.(socket);

     const payload = {
       audio_chunk: [1, 2, 3],
       context: null,
       timestamp_ms: 123,
     };

     messageHandlers.message?.(Buffer.from(JSON.stringify(payload)));

     expect(logSpy).toHaveBeenCalledWith("[Audio] Received 3 samples");
     logSpy.mockRestore();
   });

   it("accepts audio message with is_last: true", async () => {
     const onAudioMock = vi.fn();
     const { startAudioServer } = await import("./audio-ws");

     startAudioServer({ port: 8080, onAudio: onAudioMock });

     const messageHandlers: Record<string, (data: Buffer) => void> = {};
     const socket = {
       on: (event: string, handler: (data: Buffer) => void) => {
         messageHandlers[event] = handler;
       },
     };

     mockState.connectionHandler?.(socket);

     const payload = {
       audio_chunk: [4, 5, 6],
       context: null,
       ptt_channel: null,
       timestamp_ms: 456,
       is_last: true,
     };

     messageHandlers.message?.(Buffer.from(JSON.stringify(payload)));

     expect(onAudioMock).toHaveBeenCalledWith([4, 5, 6], null, true);
   });

   it("accepts audio message without is_last field (backward compat)", async () => {
     const onAudioMock = vi.fn();
     const { startAudioServer } = await import("./audio-ws");

     startAudioServer({ port: 8080, onAudio: onAudioMock });

     const messageHandlers: Record<string, (data: Buffer) => void> = {};
     const socket = {
       on: (event: string, handler: (data: Buffer) => void) => {
         messageHandlers[event] = handler;
       },
     };

     mockState.connectionHandler?.(socket);

     const payload = {
       audio_chunk: [7, 8, 9],
       context: null,
       ptt_channel: null,
       timestamp_ms: 789,
     };

     messageHandlers.message?.(Buffer.from(JSON.stringify(payload)));

     expect(onAudioMock).toHaveBeenCalledWith([7, 8, 9], null, false);
   });

   it("accepts empty audio_chunk with is_last: true (PTT release with no remaining samples)", async () => {
     const onAudioMock = vi.fn();
     const { startAudioServer } = await import("./audio-ws");

     startAudioServer({ port: 8080, onAudio: onAudioMock });

     const messageHandlers: Record<string, (data: Buffer) => void> = {};
     const socket = {
       on: (event: string, handler: (data: Buffer) => void) => {
         messageHandlers[event] = handler;
       },
     };

     mockState.connectionHandler?.(socket);

     const payload = {
       audio_chunk: [],
       context: null,
       ptt_channel: null,
       timestamp_ms: 111,
       is_last: true,
     };

     messageHandlers.message?.(Buffer.from(JSON.stringify(payload)));

     expect(onAudioMock).toHaveBeenCalledWith([], null, true);
   });

   it("rejects audio message with invalid is_last type", async () => {
     const onAudioMock = vi.fn();
     const { startAudioServer } = await import("./audio-ws");

     startAudioServer({ port: 8080, onAudio: onAudioMock });

     const messageHandlers: Record<string, (data: Buffer) => void> = {};
     const socket = {
       on: (event: string, handler: (data: Buffer) => void) => {
         messageHandlers[event] = handler;
       },
     };

     mockState.connectionHandler?.(socket);

     const payload = {
       audio_chunk: [10, 11, 12],
       context: null,
       ptt_channel: null,
       timestamp_ms: 999,
       is_last: "true",
     };

     messageHandlers.message?.(Buffer.from(JSON.stringify(payload)));

     expect(onAudioMock).not.toHaveBeenCalled();
   });
});

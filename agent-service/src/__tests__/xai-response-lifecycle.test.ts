import WebSocket from "ws";
import { XaiRealtimeClient } from "../livekit/xai-realtime";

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

function createConnectedClient(): {
  client: XaiRealtimeClient;
  mockSend: ReturnType<typeof vi.fn>;
} {
  const client = new XaiRealtimeClient({
    apiKey: "test-key",
    model: "grok-2-realtime",
    voice: "Sal",
  });

  const mockWs = new WebSocket("wss://fake");
  (mockWs as any).readyState = WebSocket.OPEN;
  const mockSend = vi.fn();
  mockWs.send = mockSend;

  (client as any).ws = mockWs;
  (client as any).state = "connected";

  return { client, mockSend };
}

function simulateServerEvent(
  client: XaiRealtimeClient,
  event: Record<string, unknown>
): void {
  (client as any).handleMessage(JSON.stringify(event));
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

    (client as any).handleMessage(
      JSON.stringify({
        type: "response.done",
      })
    );

    expect(client.getIsResponding()).toBe(false);
  });

  it("queues commit while responding", () => {
    const { client, mockSend } = createConnectedClient();

    (client as any).isResponding = true;
    client.commitAndRespond();

    expect((client as any).pendingCommit).toBe(true);
    expect(mockSend).not.toHaveBeenCalled();
  });

  it("flushes pending commit on response.done", () => {
    const { client, mockSend } = createConnectedClient();

    (client as any).isResponding = true;
    (client as any).pendingCommit = true;

    (client as any).handleMessage(
      JSON.stringify({
        type: "response.done",
      })
    );

    expect((client as any).pendingCommit).toBe(false);
    expect(client.getIsResponding()).toBe(true);
    expect(mockSend).toHaveBeenCalledTimes(2);

    const commit = JSON.parse(mockSend.mock.calls[0][0]);
    expect(commit.type).toBe("input_audio_buffer.commit");

    const responseCreate = JSON.parse(mockSend.mock.calls[1][0]);
    expect(responseCreate.type).toBe("response.create");
  });

  it("sends buffer clear before first append", () => {
    const { client, mockSend } = createConnectedClient();

    client.clearAudioBuffer();
    client.sendAudio("SGVsbG8=");

    expect(mockSend).toHaveBeenCalledTimes(2);

    const clear = JSON.parse(mockSend.mock.calls[0][0]);
    expect(clear.type).toBe("input_audio_buffer.clear");

    const append = JSON.parse(mockSend.mock.calls[1][0]);
    expect(append.type).toBe("input_audio_buffer.append");
  });

  it("sends response.cancel on 30s timeout then force resets after 2s grace", () => {
    vi.useFakeTimers();
    const { client, mockSend } = createConnectedClient();
    const forceResetSpy = vi.spyOn(client as any, "forceResetResponseState");

    client.commitAndRespond();
    expect(client.getIsResponding()).toBe(true);

    vi.advanceTimersByTime(30000);

    const timeoutCancel = mockSend.mock.calls.find((call) => {
      const event = JSON.parse(call[0]);
      return event.type === "response.cancel";
    });
    expect(timeoutCancel).toBeTruthy();
    expect(client.getIsResponding()).toBe(true);

    vi.advanceTimersByTime(2000);

    expect(forceResetSpy).toHaveBeenCalledTimes(1);
    expect(client.getIsResponding()).toBe(false);
    expect((client as any).pendingCommit).toBe(false);
    vi.useRealTimers();
  });

  it("error reset: resets response state on error event", () => {
    const { client } = createConnectedClient();

    (client as any).isResponding = true;
    (client as any).pendingCommit = true;

    simulateServerEvent(client, {
      type: "error",
      error: { message: "test failure" },
    });

    expect(client.getIsResponding()).toBe(false);
    expect((client as any).pendingCommit).toBe(false);
  });

  it("close reset: resets response state on websocket close", async () => {
    const eventHandlers: Record<string, (...args: unknown[]) => void> = {};
    (WebSocket as any).mockImplementationOnce(function () {
      (this as any).readyState = WebSocket.OPEN;
      (this as any).send = vi.fn();
      (this as any).close = vi.fn();
      (this as any).on = vi.fn(
        (event: string, cb: (...args: unknown[]) => void) => {
          eventHandlers[event] = cb;
        }
      );
    });

    const client = new XaiRealtimeClient({
      apiKey: "test-key",
      model: "grok-2-realtime",
      voice: "Sal",
    });

    const connectPromise = client.connect();
    expect(eventHandlers.open).toBeDefined();
    eventHandlers.open();
    await connectPromise;

    (client as any).isResponding = true;
    (client as any).pendingCommit = true;

    eventHandlers.close(1006, Buffer.from("closed"));

    expect(client.getIsResponding()).toBe(false);
    expect((client as any).pendingCommit).toBe(false);
  });

  it("clears timeout on normal completion without sending cancel", () => {
    vi.useFakeTimers();
    const { client, mockSend } = createConnectedClient();

    client.commitAndRespond();
    vi.advanceTimersByTime(5000);

    simulateServerEvent(client, { type: "response.done" });
    vi.advanceTimersByTime(28000);

    const timeoutCancel = mockSend.mock.calls.find((call) => {
      const event = JSON.parse(call[0]);
      return event.type === "response.cancel";
    });

    expect(timeoutCancel).toBeUndefined();
    expect(client.getIsResponding()).toBe(false);
    vi.useRealTimers();
  });

  it("clears pending commit on timeout force reset", () => {
    vi.useFakeTimers();
    const { client, mockSend } = createConnectedClient();

    client.commitAndRespond();
    client.commitAndRespond();

    expect((client as any).pendingCommit).toBe(true);

    vi.advanceTimersByTime(30000);
    vi.advanceTimersByTime(2000);

    const timeoutCancel = mockSend.mock.calls.find((call) => {
      const event = JSON.parse(call[0]);
      return event.type === "response.cancel";
    });

    expect(timeoutCancel).toBeTruthy();
    expect(client.getIsResponding()).toBe(false);
    expect((client as any).pendingCommit).toBe(false);
    vi.useRealTimers();
  });
});

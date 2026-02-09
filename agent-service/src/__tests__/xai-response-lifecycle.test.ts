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
});

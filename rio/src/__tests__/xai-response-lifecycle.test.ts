import WebSocket from "ws";
import { XaiRealtimeClient } from "../realtime/xai-realtime";

vi.mock("ws", () => {
  const MockWebSocket = vi.fn();
  Object.defineProperties(MockWebSocket, {
    OPEN: { value: 1 },
    CLOSED: { value: 3 },
  });
  MockWebSocket.prototype.readyState = 1;
  MockWebSocket.prototype.send = vi.fn();
  MockWebSocket.prototype.close = vi.fn();
  MockWebSocket.prototype.terminate = vi.fn();
  MockWebSocket.prototype.on = vi.fn();
  MockWebSocket.prototype.removeAllListeners = vi.fn();
  return { default: MockWebSocket };
});

type MockSocket = WebSocket & {
  readyState: number;
  send: ReturnType<typeof vi.fn>;
  close: ReturnType<typeof vi.fn>;
  on: ReturnType<typeof vi.fn>;
};
type RealtimeClientInternals = {
  ws: WebSocket | null;
  state: "connected";
  isResponding: boolean;
  pendingCommit: boolean;
  handleMessage(data: string): void;
  forceResetResponseState(): void;
};

function asInternals(client: XaiRealtimeClient): RealtimeClientInternals {
  return client as unknown as RealtimeClientInternals;
}

const clients: XaiRealtimeClient[] = [];
afterEach(async () => {
  for (const client of clients.splice(0)) await client.disconnect();
  vi.useRealTimers();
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

  const mockWs = new WebSocket("wss://fake") as unknown as MockSocket;
  mockWs.readyState = WebSocket.OPEN;
  const mockSend = vi.fn();
  mockWs.send = mockSend;

  const internals = asInternals(client);
  internals.ws = mockWs;
  internals.state = "connected";

  clients.push(client);
  return { client, mockSend };
}

function simulateServerEvent(
  client: XaiRealtimeClient,
  event: Record<string, unknown>,
): void {
  asInternals(client).handleMessage(JSON.stringify(event));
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

    simulateServerEvent(client, {
      type: "response.created",
      response: { id: "lifecycle-response" },
    });
    simulateServerEvent(client, {
      type: "response.done",
      response: { id: "lifecycle-response", status: "completed" },
    });

    expect(client.getIsResponding()).toBe(false);
  });

  it("queues commit while responding", () => {
    const { client, mockSend } = createConnectedClient();

    const internals = asInternals(client);
    internals.isResponding = true;
    client.commitAndRespond();

    expect(internals.pendingCommit).toBe(true);
    expect(mockSend).not.toHaveBeenCalled();
  });

  it("flushes pending commit on response.done", () => {
    const { client, mockSend } = createConnectedClient();

    const internals = asInternals(client);
    client.commitAndRespond();
    internals.handleMessage(
      JSON.stringify({ type: "response.created", response: { id: "fixture" } }),
    );
    internals.pendingCommit = true;
    mockSend.mockClear();

    internals.handleMessage(
      JSON.stringify({
        type: "response.done",
        response: { id: "fixture", status: "completed" },
      }),
    );

    expect(internals.pendingCommit).toBe(false);
    expect(client.getIsResponding()).toBe(true);
    expect(mockSend).toHaveBeenCalledTimes(2);

    const commit = JSON.parse(mockSend.mock.calls[0][0]);
    expect(commit.type).toBe("input_audio_buffer.commit");

    const responseCreate = JSON.parse(mockSend.mock.calls[1][0]);
    expect(responseCreate.type).toBe("response.create");
  });

  it("recycles the connection at the response deadline without wire cancellation", () => {
    vi.useFakeTimers();
    const { client, mockSend } = createConnectedClient();
    const forceResetSpy = vi.spyOn(
      asInternals(client),
      "forceResetResponseState",
    );

    client.commitAndRespond();
    expect(client.getIsResponding()).toBe(true);

    vi.advanceTimersByTime(30000);

    const timeoutCancel = mockSend.mock.calls.find((call) => {
      const event = JSON.parse(call[0]);
      return event.type === "response.cancel";
    });
    expect(timeoutCancel).toBeUndefined();
    expect(asInternals(client).ws).toBeNull();
    expect(client.getStatus().state).toBe("idle");
    expect(forceResetSpy).toHaveBeenCalledTimes(1);
    expect(client.getIsResponding()).toBe(false);
    expect(asInternals(client).pendingCommit).toBe(false);
    vi.useRealTimers();
  });

  it("error reset: resets response state on error event", () => {
    const { client } = createConnectedClient();

    const internals = asInternals(client);
    internals.isResponding = true;
    internals.pendingCommit = true;

    simulateServerEvent(client, {
      type: "error",
      error: { message: "test failure" },
    });

    expect(client.getIsResponding()).toBe(false);
    expect(internals.pendingCommit).toBe(false);
  });

  it("close reset: resets response state on websocket close", async () => {
    const eventHandlers: Record<string, (...args: unknown[]) => void> = {};
    vi.mocked(WebSocket).mockImplementationOnce(function (this: WebSocket) {
      const socket = this as unknown as {
        readyState: number;
        send: unknown;
        close: unknown;
        on: unknown;
        removeAllListeners: unknown;
      };
      socket.readyState = WebSocket.OPEN;
      socket.send = vi.fn();
      socket.close = vi.fn();
      socket.removeAllListeners = vi.fn();
      socket.on = vi.fn((event: string, cb: (...args: unknown[]) => void) => {
        eventHandlers[event] = cb;
      });
    });

    const client = new XaiRealtimeClient({
      apiKey: "test-key",
      model: "grok-2-realtime",
      voice: "Sal",
    });

    const connectPromise = client.connect();
    expect(eventHandlers.open).toBeDefined();
    eventHandlers.open();
    const socket = asInternals(client).ws;
    if (!socket) throw new Error("Missing fixture socket");
    const configuration = JSON.parse(
      String(vi.mocked(socket.send).mock.calls[0][0]),
    ).session;
    simulateServerEvent(client, {
      type: "session.updated",
      session: { model: "grok-voice-3.0", ...configuration },
    });
    await connectPromise;

    const internals = asInternals(client);
    internals.isResponding = true;
    internals.pendingCommit = true;

    eventHandlers.close(1006, Buffer.from("closed"));

    expect(client.getIsResponding()).toBe(false);
    expect(internals.pendingCommit).toBe(false);

    // Prevent reconnect timer leak from scheduleReconnectRetry() in close handler
    await client.disconnect();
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

    expect(asInternals(client).pendingCommit).toBe(true);

    vi.advanceTimersByTime(30000);
    vi.advanceTimersByTime(2000);

    const timeoutCancel = mockSend.mock.calls.find((call) => {
      const event = JSON.parse(call[0]);
      return event.type === "response.cancel";
    });

    expect(timeoutCancel).toBeUndefined();
    expect(client.getIsResponding()).toBe(false);
    expect(asInternals(client).pendingCommit).toBe(false);
    vi.useRealTimers();
  });
});

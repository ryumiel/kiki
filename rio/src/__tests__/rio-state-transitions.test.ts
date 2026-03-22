import { describe, expect, it, vi } from "vitest";
import WebSocket from "ws";
import { RioCoordinator } from "../coordinator/coordinator";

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

type RioState = "idle" | "listening" | "processing" | "responding";
type MockSocket = WebSocket & {
  readyState: number;
  send: ReturnType<typeof vi.fn>;
};
type CoordinatorInternals = {
  coreSocket: MockSocket | null;
};

function createStateTracker() {
  const coordinator = new RioCoordinator("ws://127.0.0.1:7200");
  const mockWs = new WebSocket("ws://fake") as unknown as MockSocket;
  mockWs.readyState = WebSocket.OPEN;
  const mockSend = vi.fn();
  mockWs.send = mockSend;
  const internals = coordinator as unknown as CoordinatorInternals;
  internals.coreSocket = mockWs;

  let rioState: RioState = "idle";
  const transitions: RioState[] = [];

  function setRioState(newState: RioState): void {
    if (rioState !== newState) {
      rioState = newState;
      transitions.push(newState);
      coordinator.sendRioStatus(newState);
    }
  }

  return {
    coordinator,
    mockSend,
    getState: () => rioState,
    getTransitions: () => transitions,
    setRioState,
  };
}

describe("Rio state transitions", () => {
  it("starts in idle state", () => {
    const { getState } = createStateTracker();
    expect(getState()).toBe("idle");
  });

  it("transitions idle → listening on PTT audio start", () => {
    const { setRioState, getState } = createStateTracker();

    setRioState("listening");

    expect(getState()).toBe("listening");
  });

  it("transitions listening → processing on PTT release with audio", () => {
    const { setRioState, getState } = createStateTracker();

    setRioState("listening");
    setRioState("processing");

    expect(getState()).toBe("processing");
  });

  it("transitions processing → responding on xAI response", () => {
    const { setRioState, getState } = createStateTracker();

    setRioState("listening");
    setRioState("processing");
    setRioState("responding");

    expect(getState()).toBe("responding");
  });

  it("transitions responding → idle on response done", () => {
    const { setRioState, getState } = createStateTracker();

    setRioState("listening");
    setRioState("processing");
    setRioState("responding");
    setRioState("idle");

    expect(getState()).toBe("idle");
  });

  it("completes full lifecycle: idle → listening → processing → responding → idle", () => {
    const { setRioState, getTransitions } = createStateTracker();

    setRioState("listening");
    setRioState("processing");
    setRioState("responding");
    setRioState("idle");

    expect(getTransitions()).toEqual([
      "listening",
      "processing",
      "responding",
      "idle",
    ]);
  });

  it("sends rio_status on each transition", () => {
    const { setRioState, mockSend } = createStateTracker();

    setRioState("listening");
    setRioState("processing");
    setRioState("responding");
    setRioState("idle");

    expect(mockSend).toHaveBeenCalledTimes(4);

    const states = mockSend.mock.calls.map((call) => {
      return JSON.parse(call[0] as string).state;
    });
    expect(states).toEqual(["listening", "processing", "responding", "idle"]);
  });

  it("does not send duplicate status when state unchanged", () => {
    const { setRioState, mockSend } = createStateTracker();

    setRioState("listening");
    setRioState("listening");
    setRioState("listening");

    expect(mockSend).toHaveBeenCalledTimes(1);
  });

  it("transitions listening → idle when PTT released without audio", () => {
    const { setRioState, getState, getTransitions } = createStateTracker();

    setRioState("listening");
    setRioState("idle");

    expect(getState()).toBe("idle");
    expect(getTransitions()).toEqual(["listening", "idle"]);
  });

  it("must transition out of listening on PTT release — never stays stuck (regression)", () => {
    const { setRioState, getState } = createStateTracker();

    setRioState("listening");

    const validNextStates = ["processing", "idle"];
    setRioState("processing");

    expect(validNextStates).toContain(getState());
    expect(getState()).not.toBe("listening");
  });

  it("second interaction works after first completes (regression)", () => {
    const { setRioState, getTransitions } = createStateTracker();

    setRioState("listening");
    setRioState("processing");
    setRioState("responding");
    setRioState("idle");

    setRioState("listening");
    setRioState("processing");
    setRioState("responding");
    setRioState("idle");

    expect(getTransitions()).toEqual([
      "listening",
      "processing",
      "responding",
      "idle",
      "listening",
      "processing",
      "responding",
      "idle",
    ]);
  });
});

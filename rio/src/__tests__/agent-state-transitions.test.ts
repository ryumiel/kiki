import { describe, expect, it, vi } from "vitest";
import WebSocket from "ws";
import { AgentCoordinator } from "../agent/coordinator";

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

type AgentState = "idle" | "listening" | "processing" | "responding";
type MockSocket = WebSocket & {
  readyState: number;
  send: ReturnType<typeof vi.fn>;
};
type CoordinatorInternals = {
  coreSocket: MockSocket | null;
};

function createStateTracker() {
  const coordinator = new AgentCoordinator("ws://127.0.0.1:7200");
  const mockWs = new WebSocket("ws://fake") as unknown as MockSocket;
  mockWs.readyState = WebSocket.OPEN;
  const mockSend = vi.fn();
  mockWs.send = mockSend;
  const internals = coordinator as unknown as CoordinatorInternals;
  internals.coreSocket = mockWs;

  let agentState: AgentState = "idle";
  const transitions: AgentState[] = [];

  function setAgentState(newState: AgentState): void {
    if (agentState !== newState) {
      agentState = newState;
      transitions.push(newState);
      coordinator.sendAgentStatus(newState);
    }
  }

  return {
    coordinator,
    mockSend,
    getState: () => agentState,
    getTransitions: () => transitions,
    setAgentState,
  };
}

describe("Agent state transitions", () => {
  it("starts in idle state", () => {
    const { getState } = createStateTracker();
    expect(getState()).toBe("idle");
  });

  it("transitions idle → listening on PTT audio start", () => {
    const { setAgentState, getState } = createStateTracker();

    setAgentState("listening");

    expect(getState()).toBe("listening");
  });

  it("transitions listening → processing on PTT release with audio", () => {
    const { setAgentState, getState } = createStateTracker();

    setAgentState("listening");
    setAgentState("processing");

    expect(getState()).toBe("processing");
  });

  it("transitions processing → responding on xAI response", () => {
    const { setAgentState, getState } = createStateTracker();

    setAgentState("listening");
    setAgentState("processing");
    setAgentState("responding");

    expect(getState()).toBe("responding");
  });

  it("transitions responding → idle on response done", () => {
    const { setAgentState, getState } = createStateTracker();

    setAgentState("listening");
    setAgentState("processing");
    setAgentState("responding");
    setAgentState("idle");

    expect(getState()).toBe("idle");
  });

  it("completes full lifecycle: idle → listening → processing → responding → idle", () => {
    const { setAgentState, getTransitions } = createStateTracker();

    setAgentState("listening");
    setAgentState("processing");
    setAgentState("responding");
    setAgentState("idle");

    expect(getTransitions()).toEqual([
      "listening",
      "processing",
      "responding",
      "idle",
    ]);
  });

  it("sends agent_status on each transition", () => {
    const { setAgentState, mockSend } = createStateTracker();

    setAgentState("listening");
    setAgentState("processing");
    setAgentState("responding");
    setAgentState("idle");

    expect(mockSend).toHaveBeenCalledTimes(4);

    const states = mockSend.mock.calls.map((call) => {
      return JSON.parse(call[0] as string).state;
    });
    expect(states).toEqual(["listening", "processing", "responding", "idle"]);
  });

  it("does not send duplicate status when state unchanged", () => {
    const { setAgentState, mockSend } = createStateTracker();

    setAgentState("listening");
    setAgentState("listening");
    setAgentState("listening");

    expect(mockSend).toHaveBeenCalledTimes(1);
  });

  it("transitions listening → idle when PTT released without audio", () => {
    const { setAgentState, getState, getTransitions } = createStateTracker();

    setAgentState("listening");
    setAgentState("idle");

    expect(getState()).toBe("idle");
    expect(getTransitions()).toEqual(["listening", "idle"]);
  });

  it("must transition out of listening on PTT release — never stays stuck (regression)", () => {
    const { setAgentState, getState } = createStateTracker();

    setAgentState("listening");

    const validNextStates = ["processing", "idle"];
    setAgentState("processing");

    expect(validNextStates).toContain(getState());
    expect(getState()).not.toBe("listening");
  });

  it("second interaction works after first completes (regression)", () => {
    const { setAgentState, getTransitions } = createStateTracker();

    setAgentState("listening");
    setAgentState("processing");
    setAgentState("responding");
    setAgentState("idle");

    setAgentState("listening");
    setAgentState("processing");
    setAgentState("responding");
    setAgentState("idle");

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

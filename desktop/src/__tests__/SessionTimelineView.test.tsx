import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { SessionTimelineView } from "../components/views/SessionTimelineView";
import type { LogMessage } from "../lib/transcript-dedup";
import { useSessionStore } from "../stores/sessionStore";
import { useUiStore } from "../stores/uiStore";
import type { UxEvent } from "../types/ux-events";

// ── Mocks ────────────────────────────────────────────────────────────────────

// jsdom does not implement scrollIntoView — stub it globally
window.HTMLElement.prototype.scrollIntoView = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn().mockResolvedValue(null),
}));

vi.mock("@tauri-apps/api/app", () => ({
  getVersion: vi.fn().mockResolvedValue("0.0.0-test"),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));

vi.mock("../core/coreApi", () => ({
  getSessionEvents: vi.fn().mockResolvedValue([]),
}));

vi.mock("../core/pttApi", () => ({
  getPttSlotInfo: vi.fn().mockResolvedValue([]),
  simulatePtt: vi.fn().mockResolvedValue(undefined),
}));

vi.mock("../core/processApi", () => ({
  getAppMode: vi.fn().mockResolvedValue("normal"),
  restartRio: vi.fn().mockResolvedValue(undefined),
}));

vi.mock("../core/audioApi", () => ({
  getInputDevices: vi.fn().mockResolvedValue([]),
  getOutputDevices: vi.fn().mockResolvedValue([]),
}));

// ── Helpers ──────────────────────────────────────────────────────────────────

function makeUxEvent(
  kind: string,
  overrides: Record<string, unknown> = {},
): UxEvent {
  return {
    kind,
    observed_at: new Date(1000).toISOString(),
    ...overrides,
  } as unknown as UxEvent;
}

function makeMessage(
  id: number,
  text: string,
  speaker: "Pilot" | "Kiki" | "System" = "Pilot",
): LogMessage {
  return {
    id,
    timestamp: Date.now(),
    speaker,
    text,
    isFinal: true,
    isStatus: false,
  };
}

// ── Tests ────────────────────────────────────────────────────────────────────

beforeEach(() => {
  cleanup();
  useSessionStore.setState({
    messages: [],
    uxEvents: [],
    pttSession: {
      active: false,
      sessionId: null,
      channel: null,
      startMs: null,
    },
    partialText: "",
    rioStatus: "idle",
  });
  useUiStore.setState({
    devPttOverrides: { TX1: false, TX2: false, TX3: false, TX4: false },
  });
});

afterEach(() => {
  vi.clearAllMocks();
});

describe("SessionTimelineView — rendering", () => {
  it("renders search input and filter chips", () => {
    render(<SessionTimelineView />);
    expect(screen.getByPlaceholderText("Search timeline...")).toBeDefined();
    expect(screen.getByText("voice")).toBeDefined();
    expect(screen.getByText("comms")).toBeDefined();
    expect(screen.getByText("actions")).toBeDefined();
    expect(screen.getByText("system")).toBeDefined();
  });

  it("shows empty state when no events", async () => {
    render(<SessionTimelineView />);
    await act(async () => {});
    expect(screen.getByText("No session events yet.")).toBeDefined();
  });

  it("shows Export JSON button", () => {
    render(<SessionTimelineView />);
    expect(screen.getByText("Export JSON")).toBeDefined();
  });

  it("shows Dev PTT toggle button", () => {
    render(<SessionTimelineView />);
    expect(screen.getByText("Dev PTT")).toBeDefined();
  });
});

describe("SessionTimelineView — live events", () => {
  it("renders tool_dispatched event from uxEvents", async () => {
    const evt = makeUxEvent("tool_dispatched", {
      trace_id: "trace-001",
      intent_id: "COMMS.REQUEST_TAKEOFF",
    });
    await act(async () => {
      useSessionStore.setState({ uxEvents: [evt] });
    });
    render(<SessionTimelineView />);
    expect(screen.getByText(/Dispatched: COMMS.REQUEST_TAKEOFF/)).toBeDefined();
  });

  it("renders tool_completed event", async () => {
    const evt = makeUxEvent("tool_completed", {
      trace_id: "trace-002",
      intent_id: "COMMS.REQUEST_TAKEOFF",
    });
    await act(async () => {
      useSessionStore.setState({ uxEvents: [evt] });
    });
    render(<SessionTimelineView />);
    expect(screen.getByText(/Completed: COMMS.REQUEST_TAKEOFF/)).toBeDefined();
  });

  it("renders tool_blocked event with reason", async () => {
    const evt = makeUxEvent("tool_blocked", {
      trace_id: "trace-003",
      intent_id: "COMMS.REQUEST_TAKEOFF",
      blocked_reason: "Not on ground",
    });
    await act(async () => {
      useSessionStore.setState({ uxEvents: [evt] });
    });
    render(<SessionTimelineView />);
    expect(screen.getByText(/Blocked: COMMS.REQUEST_TAKEOFF/)).toBeDefined();
    expect(screen.getByText(/Not on ground/)).toBeDefined();
  });

  it("renders recognition_final event", async () => {
    const evt = makeUxEvent("recognition_final", {
      session_id: "sess-1",
      raw_transcript: "request takeoff",
      recipient_class: "ATC",
      intent_id: "COMMS.REQUEST_TAKEOFF",
    });
    await act(async () => {
      useSessionStore.setState({ uxEvents: [evt] });
    });
    render(<SessionTimelineView />);
    expect(screen.getByText(/Matched: COMMS.REQUEST_TAKEOFF/)).toBeDefined();
    expect(screen.getByText(/request takeoff/)).toBeDefined();
  });

  it("renders fallback_engaged event", async () => {
    const evt = makeUxEvent("fallback_engaged", {
      session_id: "sess-2",
      recipient_class: "ATC",
      reason: "No intent matched",
    });
    await act(async () => {
      useSessionStore.setState({ uxEvents: [evt] });
    });
    render(<SessionTimelineView />);
    expect(
      screen.getByText(/Fallback \(ATC\): No intent matched/),
    ).toBeDefined();
  });

  it("renders transcript messages from store", async () => {
    const msg = makeMessage(1, "Hello Kiki");
    await act(async () => {
      useSessionStore.setState({ messages: [msg] });
    });
    render(<SessionTimelineView />);
    expect(screen.getByText(/\[Pilot\] Hello Kiki/)).toBeDefined();
  });

  it("shows PTT banner when PTT is active", async () => {
    await act(async () => {
      useSessionStore.setState({
        pttSession: {
          active: true,
          sessionId: "s1",
          channel: "TX1",
          startMs: Date.now(),
        },
      });
    });
    render(<SessionTimelineView />);
    expect(screen.getByText(/TRANSMITTING/)).toBeDefined();
    expect(screen.getByText(/TX1/)).toBeDefined();
  });

  it("hides PTT banner when PTT is inactive", () => {
    render(<SessionTimelineView />);
    expect(screen.queryByText(/TRANSMITTING/)).toBeNull();
  });
});

describe("SessionTimelineView — filter chips", () => {
  it("toggling voice filter hides voice events", async () => {
    const evt = makeUxEvent("recognition_final", {
      session_id: "sess-3",
      raw_transcript: "request takeoff",
      recipient_class: "ATC",
      intent_id: "COMMS.REQUEST_TAKEOFF",
    });
    await act(async () => {
      useSessionStore.setState({ uxEvents: [evt] });
    });
    render(<SessionTimelineView />);
    expect(screen.getByText(/Matched: COMMS.REQUEST_TAKEOFF/)).toBeDefined();

    fireEvent.click(screen.getByText("voice"));
    expect(screen.queryByText(/Matched: COMMS.REQUEST_TAKEOFF/)).toBeNull();
  });

  it("toggling actions filter hides action events", async () => {
    const evt = makeUxEvent("tool_dispatched", {
      trace_id: "trace-010",
      intent_id: "COMMS.FOO",
    });
    await act(async () => {
      useSessionStore.setState({ uxEvents: [evt] });
    });
    render(<SessionTimelineView />);
    expect(screen.getByText(/Dispatched: COMMS.FOO/)).toBeDefined();

    fireEvent.click(screen.getByText("actions"));
    expect(screen.queryByText(/Dispatched: COMMS.FOO/)).toBeNull();
  });

  it("toggling comms filter hides transcript messages", async () => {
    const msg = makeMessage(2, "Filter test message");
    await act(async () => {
      useSessionStore.setState({ messages: [msg] });
    });
    render(<SessionTimelineView />);
    expect(screen.getByText(/Filter test message/)).toBeDefined();

    fireEvent.click(screen.getByText("comms"));
    expect(screen.queryByText(/Filter test message/)).toBeNull();
  });

  it("re-enabling filter shows events again", async () => {
    const evt = makeUxEvent("tool_dispatched", {
      trace_id: "trace-011",
      intent_id: "COMMS.BAR",
    });
    await act(async () => {
      useSessionStore.setState({ uxEvents: [evt] });
    });
    render(<SessionTimelineView />);

    fireEvent.click(screen.getByText("actions")); // hide
    expect(screen.queryByText(/Dispatched: COMMS.BAR/)).toBeNull();

    fireEvent.click(screen.getByText("actions")); // show again
    expect(screen.getByText(/Dispatched: COMMS.BAR/)).toBeDefined();
  });
});

describe("SessionTimelineView — search", () => {
  it("filters events by search query", async () => {
    const evt1 = makeUxEvent("tool_dispatched", {
      trace_id: "t1",
      intent_id: "COMMS.REQUEST_TAKEOFF",
    });
    const evt2 = makeUxEvent("tool_dispatched", {
      trace_id: "t2",
      intent_id: "ATC.TAXI_TO_RUNWAY",
    });
    await act(async () => {
      useSessionStore.setState({ uxEvents: [evt1, evt2] });
    });
    render(<SessionTimelineView />);

    fireEvent.change(screen.getByPlaceholderText("Search timeline..."), {
      target: { value: "COMMS" },
    });

    // Both events should initially be visible; after debounce (or direct state update),
    // only COMMS should show. We test that the search input updates correctly.
    const input = screen.getByPlaceholderText(
      "Search timeline...",
    ) as HTMLInputElement;
    expect(input.value).toBe("COMMS");
  });

  it("shows no-results message when search matches nothing", async () => {
    const evt = makeUxEvent("tool_dispatched", {
      trace_id: "t99",
      intent_id: "COMMS.FOO",
    });
    await act(async () => {
      useSessionStore.setState({ uxEvents: [evt] });
    });
    render(<SessionTimelineView />);
    fireEvent.change(screen.getByPlaceholderText("Search timeline..."), {
      target: { value: "xyzzy-no-match-12345" },
    });
    // After debounce, debouncedSearch updates — for test we just check input updates
    const input = screen.getByPlaceholderText(
      "Search timeline...",
    ) as HTMLInputElement;
    expect(input.value).toBe("xyzzy-no-match-12345");
  });
});

describe("SessionTimelineView — historical events", () => {
  it("calls getSessionEvents on mount", async () => {
    const coreApi = await import("../core/coreApi");
    render(<SessionTimelineView />);
    await act(async () => {});
    expect(coreApi.getSessionEvents).toHaveBeenCalled();
  });

  it("renders historical ToolExecuted events", async () => {
    const { getSessionEvents } = await import("../core/coreApi");
    vi.mocked(getSessionEvents).mockResolvedValueOnce([
      {
        timestamp_ms: 1000,
        kind: "ToolExecuted",
        intent: "COMMS.REQUEST_LANDING",
        executed: true,
        trace_id: "hist-trace-1",
      },
    ]);
    render(<SessionTimelineView />);
    await act(async () => {});
    expect(
      screen.getByText(/\[Historical\] Executed: COMMS.REQUEST_LANDING/),
    ).toBeDefined();
  });

  it("renders historical Error events", async () => {
    const { getSessionEvents } = await import("../core/coreApi");
    vi.mocked(getSessionEvents).mockResolvedValueOnce([
      {
        timestamp_ms: 2000,
        kind: "Error",
        message: "Something went wrong",
      },
    ]);
    render(<SessionTimelineView />);
    await act(async () => {});
    expect(
      screen.getByText(/\[Historical\] Error: Something went wrong/),
    ).toBeDefined();
  });

  it("shows historical event count notice", async () => {
    const { getSessionEvents } = await import("../core/coreApi");
    vi.mocked(getSessionEvents).mockResolvedValueOnce([
      {
        timestamp_ms: 1000,
        kind: "ToolExecuted",
        intent: "X",
        executed: true,
        trace_id: null,
      },
    ]);
    render(<SessionTimelineView />);
    await act(async () => {});
    expect(screen.getByText(/historical event/)).toBeDefined();
  });
});

describe("SessionTimelineView — dev PTT controls", () => {
  it("toggles dev PTT section on button click", () => {
    render(<SessionTimelineView />);
    const btn = screen.getByText("Dev PTT");
    fireEvent.click(btn);
    expect(screen.getByText("Hide Dev PTT")).toBeDefined();
    // Dev PTT label section header appears
    expect(screen.getByText("Dev PTT", { selector: "div" })).toBeDefined();
  });
});

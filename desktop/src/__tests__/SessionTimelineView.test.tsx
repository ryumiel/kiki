import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { SessionTimelineView } from "../components/views/SessionTimelineView";
import { getSessionEvents } from "../core/coreApi";
import type { LogMessage } from "../lib/transcript-dedup";
import { useSessionStore } from "../stores/sessionStore";
import { useUiStore } from "../stores/uiStore";
import type { ActionOutcomeEvent, VoiceSessionEvent } from "../types/ux-events";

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

function makeVoiceEvent(
  kind: string,
  overrides: Record<string, unknown> = {},
): VoiceSessionEvent {
  return {
    kind,
    observed_at: new Date(1000).toISOString(),
    ...overrides,
  } as unknown as VoiceSessionEvent;
}

function makeActionEvent(
  kind: string,
  overrides: Record<string, unknown> = {},
): ActionOutcomeEvent {
  return {
    kind,
    observed_at: new Date(1000).toISOString(),
    ...overrides,
  } as unknown as ActionOutcomeEvent;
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
    voiceSessionEvents: [],
    actionOutcomeEvents: [],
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
    expect(
      screen.getByRole("button", { name: "Export 0 visible events as JSON" }),
    ).toBeDefined();
  });

  it("shows Dev PTT toggle button", () => {
    render(<SessionTimelineView />);
    expect(screen.getByText("Dev PTT")).toBeDefined();
  });
});

describe("SessionTimelineView — live events", () => {
  it("renders tool_dispatched event from actionOutcomeEvents", async () => {
    const evt = makeActionEvent("tool_dispatched", {
      trace_id: "trace-001",
      intent_id: "COMMS.REQUEST_TAKEOFF",
    });
    await act(async () => {
      useSessionStore.setState({ actionOutcomeEvents: [evt] });
    });
    render(<SessionTimelineView />);
    expect(screen.getByText(/Dispatched: COMMS.REQUEST_TAKEOFF/)).toBeDefined();
  });

  it("renders queued admission without completion", async () => {
    await act(async () => {
      useSessionStore.setState({
        actionOutcomeEvents: [
          makeActionEvent("tool_queued", {
            trace_id: "queue-trace",
            intent_id: "COMMS.REQUEST_TAKEOFF",
          }),
        ],
      });
    });
    render(<SessionTimelineView />);
    expect(screen.getByText(/Queued: COMMS.REQUEST_TAKEOFF/)).toBeDefined();
    expect(screen.queryByText(/Completed:/)).toBeNull();
  });

  it("renders tool_completed event", async () => {
    const evt = makeActionEvent("tool_completed", {
      trace_id: "trace-002",
      intent_id: "COMMS.REQUEST_TAKEOFF",
    });
    await act(async () => {
      useSessionStore.setState({ actionOutcomeEvents: [evt] });
    });
    render(<SessionTimelineView />);
    expect(screen.getByText(/Completed: COMMS.REQUEST_TAKEOFF/)).toBeDefined();
  });

  it("renders tool_blocked event with reason", async () => {
    const evt = makeActionEvent("tool_blocked", {
      trace_id: "trace-003",
      intent_id: "COMMS.REQUEST_TAKEOFF",
      blocked_reason: "Not on ground",
    });
    await act(async () => {
      useSessionStore.setState({ actionOutcomeEvents: [evt] });
    });
    render(<SessionTimelineView />);
    expect(screen.getByText(/Blocked: COMMS.REQUEST_TAKEOFF/)).toBeDefined();
    expect(screen.getByText(/Not on ground/)).toBeDefined();
  });

  it("drops unknown action-outcome kinds instead of crashing", async () => {
    const evt = makeActionEvent("tool_future", {
      trace_id: "trace-unknown",
      intent_id: "COMMS.UNKNOWN",
    });
    await act(async () => {
      useSessionStore.setState({ actionOutcomeEvents: [evt] });
    });
    render(<SessionTimelineView />);
    await act(async () => {});
    expect(screen.getByText("No session events yet.")).toBeDefined();
  });

  it("renders recognition_final event", async () => {
    const evt = makeVoiceEvent("recognition_final", {
      session_id: "sess-1",
      raw_transcript: "request takeoff",
      recipient_class: "ATC",
      intent_id: "COMMS.REQUEST_TAKEOFF",
      trace_id: "trace-voice-1",
    });
    await act(async () => {
      useSessionStore.setState({ voiceSessionEvents: [evt] });
    });
    render(<SessionTimelineView />);
    expect(screen.getByText(/Matched: COMMS.REQUEST_TAKEOFF/)).toBeDefined();
    expect(screen.getByText(/request takeoff/)).toBeDefined();
    expect(screen.getByTitle("trace: trace-voice-1")).toBeDefined();
  });

  it("renders fallback_engaged event", async () => {
    const evt = makeVoiceEvent("fallback_engaged", {
      session_id: "sess-2",
      recipient_class: "ATC",
      reason: "No intent matched",
    });
    await act(async () => {
      useSessionStore.setState({ voiceSessionEvents: [evt] });
    });
    render(<SessionTimelineView />);
    expect(
      screen.getByText(/Fallback \(ATC\): No intent matched/),
    ).toBeDefined();
  });

  it("renders warning ux events after the channel split", async () => {
    await act(async () => {
      useSessionStore.setState({
        uxEvents: [
          {
            kind: "audio_backpressure",
            observed_at: new Date(1000).toISOString(),
            session_id: "sess-warn",
            delta_dropped_chunks: 2,
            delta_dropped_16k_chunks: 1,
            delta_dropped_ms: 80,
            cumulative_dropped_chunks: 2,
            cumulative_dropped_16k_chunks: 1,
          },
          {
            kind: "audio_capture_failed",
            observed_at: new Date(2000).toISOString(),
            error: "mic unavailable",
          },
        ],
      });
    });
    render(<SessionTimelineView />);
    expect(screen.getByText(/Audio backpressure — 80ms lost/)).toBeDefined();
    expect(
      screen.getByText(/Audio capture failed — mic unavailable/),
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
    const evt = makeVoiceEvent("recognition_final", {
      session_id: "sess-3",
      raw_transcript: "request takeoff",
      recipient_class: "ATC",
      intent_id: "COMMS.REQUEST_TAKEOFF",
    });
    await act(async () => {
      useSessionStore.setState({ voiceSessionEvents: [evt] });
    });
    render(<SessionTimelineView />);
    expect(screen.getByText(/Matched: COMMS.REQUEST_TAKEOFF/)).toBeDefined();

    fireEvent.click(screen.getByText("voice"));
    expect(screen.queryByText(/Matched: COMMS.REQUEST_TAKEOFF/)).toBeNull();
  });

  it("toggling actions filter hides action events", async () => {
    const evt = makeActionEvent("tool_dispatched", {
      trace_id: "trace-010",
      intent_id: "COMMS.FOO",
    });
    await act(async () => {
      useSessionStore.setState({ actionOutcomeEvents: [evt] });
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
    const evt = makeActionEvent("tool_dispatched", {
      trace_id: "trace-011",
      intent_id: "COMMS.BAR",
    });
    await act(async () => {
      useSessionStore.setState({ actionOutcomeEvents: [evt] });
    });
    render(<SessionTimelineView />);

    fireEvent.click(screen.getByText("actions")); // hide
    expect(screen.queryByText(/Dispatched: COMMS.BAR/)).toBeNull();

    fireEvent.click(screen.getByText("actions")); // show again
    expect(screen.getByText(/Dispatched: COMMS.BAR/)).toBeDefined();
  });
});

describe("SessionTimelineView — search", () => {
  type Page = Awaited<ReturnType<typeof getSessionEvents>>;
  const more = "Load more historical events";
  const loading = "Loading historical events...";

  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  function page(label: string, count = 1): Page {
    return Array.from({ length: count }, (_, i) => ({
      kind: "Error",
      message: label + "-" + i,
      timestamp_ms: 1000 + i,
    }));
  }

  function nextRequest() {
    let resolve!: (rows: Page) => void;
    let reject!: (reason: Error) => void;
    const promise = new Promise<Page>((done, fail) => {
      resolve = done;
      reject = fail;
    });
    vi.mocked(getSessionEvents).mockReturnValueOnce(promise);
    return { resolve, reject };
  }

  async function search(query: string) {
    const request = nextRequest();
    fireEvent.change(screen.getByPlaceholderText("Search timeline..."), {
      target: { value: query },
    });
    await act(async () => vi.advanceTimersByTimeAsync(300));
    expect(getSessionEvents).toHaveBeenLastCalledWith(undefined, query, 0, 50);
    return request;
  }

  const traced = {
    kind: "ToolExecuted",
    timestamp_ms: 1000,
    intent: "COMMS.FOO",
    executed: true,
    trace_id: "Trace-ABC",
  } as const;

  it.each([
    "trace-abc",
    "Ce-aB",
  ])("keeps historical trace match %s through category changes", async (query) => {
    render(<SessionTimelineView />);
    const request = await search(query);
    await act(async () => request.resolve([traced]));
    expect(screen.getByText(/Historical.*COMMS.FOO/)).toBeDefined();
    expect(screen.queryByText("No events match your search.")).toBeNull();
    const actions = screen.getByRole("button", { name: "actions" });
    fireEvent.click(actions);
    expect(
      screen.getByText(/Events are hidden by category filters/),
    ).toBeDefined();
    expect(screen.getByText("Export 0 visible events as JSON")).toBeDefined();
    expect(screen.queryByText(/Showing .* historical event/)).toBeNull();
    fireEvent.click(actions);
    expect(screen.getByText(/Historical.*COMMS.FOO/)).toBeDefined();
    expect(screen.getByText(/Showing 1 historical event/)).toBeDefined();
    expect(screen.getByText("1 event")).toBeDefined();
    expect(screen.getByText("Export 1 visible event as JSON")).toBeDefined();
  });

  it("keeps only the live replacement of a trace match", async () => {
    render(<SessionTimelineView />);
    const request = await search("trace-abc");
    await act(async () => request.resolve([traced]));
    act(() =>
      useSessionStore.setState({
        actionOutcomeEvents: [
          makeActionEvent("tool_completed", {
            trace_id: traced.trace_id,
            intent_id: traced.intent,
          }),
          makeActionEvent("tool_completed", {
            trace_id: traced.trace_id,
            intent_id: "OTHER",
          }),
        ],
      }),
    );
    expect(screen.getByText("Completed: COMMS.FOO")).toBeDefined();
    expect(screen.getByText("1 event")).toBeDefined();
    const blob = vi.spyOn(window, "Blob");
    const click = vi
      .spyOn(HTMLAnchorElement.prototype, "click")
      .mockImplementation(() => {});
    vi.stubGlobal(
      "URL",
      class extends URL {
        static createObjectURL = () => "blob:test";
        static revokeObjectURL = vi.fn();
      },
    );
    try {
      fireEvent.click(screen.getByText("Export 1 visible event as JSON"));
      expect(JSON.parse(String(blob.mock.calls[0][0]?.[0]))).toEqual([
        expect.objectContaining({
          kind: "tool_completed",
          traceId: traced.trace_id,
        }),
      ]);
    } finally {
      blob.mockRestore();
      click.mockRestore();
      vi.unstubAllGlobals();
    }
  });

  it("still searches intent and error text without a trace ID", async () => {
    render(<SessionTimelineView />);
    const rows: Page = [{ ...traced, trace_id: undefined }, ...page("Timeout")];
    for (const [query, result] of [
      ["foo", /Historical.*COMMS.FOO/],
      ["TIME", /Timeout/],
      ["trace-abc", /No events match your search/],
    ] as const) {
      const request = await search(query);
      await act(async () => request.resolve(rows));
      expect(screen.getByText(result)).toBeDefined();
    }
  });

  it("filters live events and shows the empty state after debounce", async () => {
    useSessionStore.setState({
      actionOutcomeEvents: [
        makeActionEvent("tool_dispatched", {
          trace_id: "t1",
          intent_id: "COMMS.FOO",
        }),
        makeActionEvent("tool_dispatched", {
          trace_id: "t2",
          intent_id: "ATC.BAR",
        }),
      ],
    });
    render(<SessionTimelineView />);
    expect(screen.getByText(/ATC.BAR/)).toBeDefined();
    const first = await search("COMMS");
    await act(async () => first.resolve([]));
    expect(screen.getByText(/COMMS.FOO/)).toBeDefined();
    expect(screen.queryByText(/ATC.BAR/)).toBeNull();
    const second = await search("absent");
    await act(async () => second.resolve([]));
    expect(screen.getByText("No events match your search.")).toBeDefined();
  });

  it("keeps the latest full page and offset after a stale first page", async () => {
    render(<SessionTimelineView />);
    const a = await search("alpha");
    const b = await search("beta");
    await act(async () => b.resolve(page("beta", 50)));
    await act(async () => a.resolve(page("alpha")));
    expect(screen.getByText(/beta-49/)).toBeDefined();
    expect(screen.getByText(/Showing 50 historical events/)).toBeDefined();
    const last = nextRequest();
    fireEvent.click(screen.getByText(more));
    expect(getSessionEvents).toHaveBeenLastCalledWith(
      undefined,
      "beta",
      50,
      50,
    );
    await act(async () => last.resolve(page("beta-last")));
    expect(screen.getByText(/beta-last/)).toBeDefined();
    expect(screen.queryByText(more)).toBeNull();
  });

  it("keeps loading through stale failures and reports the current failure", async () => {
    render(<SessionTimelineView />);
    const a = await search("alpha");
    const b = await search("beta");
    await act(async () => a.reject(new Error("old failure")));
    expect(screen.queryByText(/old failure/)).toBeNull();
    expect(screen.getByText(loading)).toBeDefined();
    await act(async () => b.reject(new Error("current failure")));
    expect(screen.getByText(/current failure/)).toBeDefined();
    expect(screen.queryByText(loading)).toBeNull();
  });

  it("discards an older search's pending additional page", async () => {
    render(<SessionTimelineView />);
    const a = await search("alpha");
    await act(async () => a.resolve(page("alpha", 50)));
    const append = nextRequest();
    fireEvent.click(screen.getByText(more));
    expect(getSessionEvents).toHaveBeenLastCalledWith(
      undefined,
      "alpha",
      50,
      50,
    );
    const b = await search("beta");
    await act(async () => b.resolve(page("beta", 50)));
    await act(async () => append.resolve(page("alpha-beta-stale")));
    expect(screen.queryByText(/alpha-beta-stale/)).toBeNull();
    expect(screen.getByText(/beta-49/)).toBeDefined();
    expect(screen.getByText(more)).toBeDefined();
  });

  it("distinguishes repeated searches for the same text", async () => {
    render(<SessionTimelineView />);
    const first = await search("alpha");
    const middle = await search("beta");
    const last = await search("alpha");
    await act(async () => last.resolve(page("alpha-new")));
    await act(async () => middle.resolve([]));
    await act(async () => first.resolve(page("alpha-old")));
    expect(screen.getByText(/alpha-new/)).toBeDefined();
    expect(screen.queryByText(/alpha-old/)).toBeNull();
  });
});

describe("SessionTimelineView — historical events", () => {
  it("includes the latest persisted event on page one and displays both pages chronologically", async () => {
    const records = Array.from({ length: 60 }, (_, index) => ({
      timestamp_ms: 60 - index,
      kind: "Error" as const,
      message: `record ${60 - index}`,
    }));
    vi.mocked(getSessionEvents)
      .mockResolvedValueOnce(records.slice(0, 50))
      .mockResolvedValueOnce(records.slice(50));

    render(<SessionTimelineView />);
    const summaries = () =>
      screen
        .getAllByText(/Historical.*Error: record/)
        .map((row) => row.textContent);
    const chronological = records
      .reverse()
      .map((record) => `[Historical] Error: ${record.message}`);
    await screen.findByText(/Historical.*Error: record 60$/);
    expect(getSessionEvents).toHaveBeenCalledWith(undefined, undefined, 0, 50);
    expect(summaries()).toEqual(chronological.slice(10));

    fireEvent.click(screen.getByText("Load more historical events"));
    await screen.findByText(/Historical.*Error: record 1$/);
    expect(getSessionEvents).toHaveBeenLastCalledWith(
      undefined,
      undefined,
      50,
      50,
    );
    expect(summaries()).toEqual(chronological);
  });

  it("calls getSessionEvents on mount", async () => {
    const coreApi = await import("../core/coreApi");
    render(<SessionTimelineView />);
    await act(async () => {});
    expect(coreApi.getSessionEvents).toHaveBeenCalled();
  });

  it("renders historical queued admission without executed wording", async () => {
    const { getSessionEvents } = await import("../core/coreApi");
    vi.mocked(getSessionEvents).mockResolvedValueOnce([
      {
        timestamp_ms: 1000,
        kind: "ToolExecuted",
        intent: "COMMS.REQUEST_LANDING",
        executed: true,
        outcome: "queued",
        trace_id: "queued-history",
      },
    ]);
    render(<SessionTimelineView />);
    await act(async () => {});
    expect(
      screen.getByText(/Historical.*Queued: COMMS.REQUEST_LANDING/),
    ).toBeDefined();
    expect(screen.queryByText(/Historical.*Executed:/)).toBeNull();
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

  it("suppresses matching historical terminal outcomes while live events exist", async () => {
    const { getSessionEvents } = await import("../core/coreApi");
    vi.mocked(getSessionEvents).mockResolvedValueOnce([
      {
        timestamp_ms: 1000,
        kind: "ToolExecuted",
        intent: "COMMS.REQUEST_LANDING",
        executed: true,
        trace_id: "shared-trace",
      },
    ]);
    await act(async () => {
      useSessionStore.setState({
        actionOutcomeEvents: [
          makeActionEvent("tool_completed", {
            trace_id: "shared-trace",
            intent_id: "COMMS.REQUEST_LANDING",
          }),
        ],
      });
    });

    render(<SessionTimelineView />);
    await act(async () => {});

    expect(screen.getByText(/Completed: COMMS.REQUEST_LANDING/)).toBeDefined();
    expect(
      screen.queryByText(/\[Historical\] Executed: COMMS.REQUEST_LANDING/),
    ).toBeNull();
  });

  it("preserves unknown historical outcomes beside a live blocked event", async () => {
    const { getSessionEvents } = await import("../core/coreApi");
    // The Rust Option<bool> DTO serializes an unknown execution value as null.
    vi.mocked(getSessionEvents).mockResolvedValueOnce(
      JSON.parse(
        '[{"timestamp_ms":1000,"kind":"ToolExecuted","intent":"COMMS.REQUEST_LANDING","executed":null,"trace_id":"shared-trace"}]',
      ),
    );
    useSessionStore.setState({
      actionOutcomeEvents: [
        makeActionEvent("tool_blocked", {
          trace_id: "shared-trace",
          intent_id: "COMMS.REQUEST_LANDING",
        }),
      ],
    });

    render(<SessionTimelineView />);
    await act(async () => {});

    expect(
      screen.getByText(/\[Historical\] Blocked: COMMS.REQUEST_LANDING/),
    ).toBeDefined();
  });

  it("restores historical terminal outcomes after live events are cleared", async () => {
    const { getSessionEvents } = await import("../core/coreApi");
    vi.mocked(getSessionEvents).mockResolvedValueOnce([
      {
        timestamp_ms: 1000,
        kind: "ToolExecuted",
        intent: "COMMS.REQUEST_LANDING",
        executed: true,
        trace_id: "shared-trace",
      },
    ]);
    await act(async () => {
      useSessionStore.setState({
        actionOutcomeEvents: [
          makeActionEvent("tool_completed", {
            trace_id: "shared-trace",
            intent_id: "COMMS.REQUEST_LANDING",
          }),
        ],
      });
    });

    render(<SessionTimelineView />);
    await act(async () => {});
    await act(async () => {
      useSessionStore.setState({ actionOutcomeEvents: [] });
    });

    expect(
      screen.getByText(/\[Historical\] Executed: COMMS.REQUEST_LANDING/),
    ).toBeDefined();
  });

  it("keeps historical outcomes with a different intent or blocked meaning", async () => {
    const { getSessionEvents } = await import("../core/coreApi");
    vi.mocked(getSessionEvents).mockResolvedValueOnce([
      {
        timestamp_ms: 1000,
        kind: "ToolExecuted",
        intent: "COMMS.REQUEST_LANDING",
        executed: true,
        trace_id: "shared-trace",
      },
      {
        timestamp_ms: 1001,
        kind: "ToolExecuted",
        intent: "COMMS.REQUEST_TAKEOFF",
        executed: false,
        trace_id: "shared-trace",
      },
    ]);
    await act(async () => {
      useSessionStore.setState({
        actionOutcomeEvents: [
          makeActionEvent("tool_completed", {
            trace_id: "shared-trace",
            intent_id: "COMMS.REQUEST_TAKEOFF",
          }),
        ],
      });
    });

    render(<SessionTimelineView />);
    await act(async () => {});

    expect(
      screen.getByText(/\[Historical\] Executed: COMMS.REQUEST_LANDING/),
    ).toBeDefined();
    expect(
      screen.getByText(/\[Historical\] Blocked: COMMS.REQUEST_TAKEOFF/),
    ).toBeDefined();
  });

  it("keeps historical records for live dispatches and absent trace IDs", async () => {
    const { getSessionEvents } = await import("../core/coreApi");
    vi.mocked(getSessionEvents).mockResolvedValueOnce([
      {
        timestamp_ms: 1000,
        kind: "ToolExecuted",
        intent: "COMMS.DISPATCHED",
        executed: true,
        trace_id: "shared-trace",
      },
      {
        timestamp_ms: 1001,
        kind: "ToolExecuted",
        intent: "COMMS.UNTRACED",
        executed: true,
        trace_id: null,
      },
    ]);
    await act(async () => {
      useSessionStore.setState({
        actionOutcomeEvents: [
          makeActionEvent("tool_dispatched", {
            trace_id: "shared-trace",
            intent_id: "COMMS.DISPATCHED",
          }),
          makeActionEvent("tool_completed", {
            trace_id: "shared-trace",
            intent_id: "COMMS.UNTRACED",
          }),
        ],
      });
    });

    render(<SessionTimelineView />);
    await act(async () => {});

    expect(screen.getByText(/Dispatched: COMMS.DISPATCHED/)).toBeDefined();
    expect(
      screen.getByText(/\[Historical\] Executed: COMMS.DISPATCHED/),
    ).toBeDefined();
    expect(
      screen.getByText(/\[Historical\] Executed: COMMS.UNTRACED/),
    ).toBeDefined();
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

describe("SessionTimelineView — visible export", () => {
  it("exports the displayed selection in order, resets filters, and exports an empty array", async () => {
    const voice = makeVoiceEvent("recognition_final", {
      raw_transcript: "shared voice",
      intent_id: "VOICE.SHARED",
    });
    const action = makeActionEvent("tool_dispatched", {
      observed_at: new Date(2000).toISOString(),
      trace_id: "t",
      intent_id: "SHARED.ACTION",
    });
    useSessionStore.setState({
      voiceSessionEvents: [voice],
      actionOutcomeEvents: [action],
    });
    const blobs: Blob[] = [];
    const create = vi.fn((blob: Blob) => {
      blobs.push(blob);
      return "blob:test";
    });
    vi.stubGlobal(
      "URL",
      class extends URL {
        static createObjectURL = create;
        static revokeObjectURL = vi.fn();
      },
    );
    const click = vi
      .spyOn(HTMLAnchorElement.prototype, "click")
      .mockImplementation(() => {});
    render(<SessionTimelineView />);
    await act(async () => {});
    const voiceButton = screen.getByRole("button", { name: "voice" });
    expect(voiceButton.getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(voiceButton);
    expect(voiceButton.getAttribute("aria-pressed")).toBe("false");
    fireEvent.change(screen.getByPlaceholderText("Search timeline..."), {
      target: { value: "shared" },
    });
    await waitFor(() =>
      expect(vi.mocked(getSessionEvents)).toHaveBeenCalledWith(
        undefined,
        "shared",
        0,
        50,
      ),
    );
    expect(
      screen.getByRole("button", { name: "Export 1 visible event as JSON" }),
    ).toBeDefined();
    fireEvent.click(
      screen.getByRole("button", { name: "Export 1 visible event as JSON" }),
    );
    fireEvent.click(screen.getByRole("button", { name: "actions" }));
    expect(
      screen.getByText(/Events are hidden by category filters/),
    ).toBeDefined();
    fireEvent.click(
      screen.getByRole("button", { name: "Export 0 visible events as JSON" }),
    );
    fireEvent.click(screen.getByRole("button", { name: "Reset filters" }));
    expect(
      (screen.getByPlaceholderText("Search timeline...") as HTMLInputElement)
        .value,
    ).toBe("shared");
    expect(
      screen.getByRole("button", { name: "Export 2 visible events as JSON" }),
    ).toBeDefined();
    fireEvent.click(
      screen.getByRole("button", { name: "Export 2 visible events as JSON" }),
    );
    fireEvent.change(screen.getByPlaceholderText("Search timeline..."), {
      target: { value: "unmatched" },
    });
    await waitFor(() =>
      expect(screen.getByText("No events match your search.")).toBeDefined(),
    );
    const read = (blob: Blob) =>
      new Promise<string>((resolve, reject) => {
        const reader = new FileReader();
        reader.onload = () => resolve(reader.result as string);
        reader.onerror = reject;
        reader.readAsText(blob);
      });
    expect(
      JSON.parse(await read(blobs[0])).map(
        (e: { category: string }) => e.category,
      ),
    ).toEqual(["actions"]);
    expect(JSON.parse(await read(blobs[1]))).toEqual([]);
    expect(
      JSON.parse(await read(blobs[2])).map(
        (e: { category: string }) => e.category,
      ),
    ).toEqual(["voice", "actions"]);
    click.mockRestore();
    vi.unstubAllGlobals();
  });

  it("shows preparation failure and allows retry", async () => {
    const create = vi
      .fn()
      .mockImplementationOnce(() => {
        throw new Error("failed");
      })
      .mockReturnValue("blob:test");
    vi.stubGlobal(
      "URL",
      class extends URL {
        static createObjectURL = create;
        static revokeObjectURL = vi.fn();
      },
    );
    const click = vi
      .spyOn(HTMLAnchorElement.prototype, "click")
      .mockImplementation(() => {});
    const error = vi.spyOn(console, "error").mockImplementation(() => {});
    render(<SessionTimelineView />);
    await act(async () => {});
    const button = screen.getByRole("button", {
      name: "Export 0 visible events as JSON",
    });
    fireEvent.click(button);
    expect(screen.getByRole("alert").textContent).toContain(
      "Try exporting again",
    );
    fireEvent.click(button);
    expect(screen.queryByRole("alert")).toBeNull();
    expect(click).toHaveBeenCalledOnce();
    click.mockRestore();
    error.mockRestore();
    vi.unstubAllGlobals();
  });
});

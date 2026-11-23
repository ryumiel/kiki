import { act, cleanup, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { ActionFeedbackView } from "../components/views/ActionFeedbackView";
import { VoiceHudView } from "../components/views/VoiceHudView";
import { useSessionStore } from "../stores/sessionStore";
import type { ActionOutcomeEvent, VoiceSessionEvent } from "../types/ux-events";

const time = "2026-11-23T01:00:00Z";
const ambiguity: VoiceSessionEvent = {
  kind: "ambiguous_recipient",
  session_id: "old",
  observed_at: time,
  recipient_class: "wingman",
  candidates: ["Ford", "Fury"],
};
const final = (session: string, trace: string): VoiceSessionEvent => ({
  kind: "recognition_final",
  session_id: session,
  trace_id: trace,
  intent_id: "intent",
  observed_at: time,
  recipient_class: "wingman",
  raw_transcript: "same phrase",
});
const action = (
  kind: "tool_dispatched" | "tool_completed" | "tool_queued",
  session: string | null,
  trace = "trace",
  observed_at = time,
): ActionOutcomeEvent => ({
  kind,
  session_id: session,
  trace_id: trace,
  intent_id: "intent",
  observed_at,
});
afterEach(() => {
  cleanup();
  useSessionStore.setState({ voiceSessionEvents: [], actionOutcomeEvents: [] });
});

describe("voice and action evidence", () => {
  it("retires guidance after a later final and retains context across sessions", () => {
    useSessionStore.setState({
      voiceSessionEvents: [ambiguity, final("old", "a")],
    });
    render(<VoiceHudView />);
    expect(screen.getByText("No active recipient guidance")).toBeDefined();
    expect(screen.getByText(/Session: old/)).toBeDefined();
    act(() =>
      useSessionStore.setState({
        voiceSessionEvents: [ambiguity, final("old", "a"), final("new", "b")],
      }),
    );
    expect(screen.queryByText("Ambiguous Recipient")).toBeNull();
    expect(screen.getByText("Recipient Guidance History")).toBeDefined();
    const begin: VoiceSessionEvent = {
      kind: "ptt_session_begin",
      session_id: "new",
      channel: "radio",
      ptt_start_ms: 1,
      observed_at: time,
    };
    const fallback: VoiceSessionEvent = {
      kind: "fallback_engaged",
      session_id: "old",
      recipient_class: "wingman",
      reason: "unmatched",
      observed_at: time,
    };
    act(() =>
      useSessionStore.setState({
        voiceSessionEvents: [ambiguity, fallback, begin, final("old", "a")],
      }),
    );
    expect(screen.queryByText("Ambiguous Recipient")).toBeNull();
    expect(screen.queryByText("Last Fallback")).toBeNull();
    expect(screen.getByText("wingman: unmatched")).toBeDefined();
  });

  it("retains distinct recognition finals observed in the same second", () => {
    const first = final("one", "a");
    const second = {
      ...final("one", "b"),
      raw_transcript: "second phrase",
    } as VoiceSessionEvent;
    useSessionStore.setState({ voiceSessionEvents: [first, second] });
    render(<VoiceHudView />);
    expect(screen.getByText("same phrase")).toBeDefined();
    expect(screen.getAllByText("second phrase")).toHaveLength(2);
  });

  it("processes same-second updates consistently when live, reopened and replayed", () => {
    const dispatch = action("tool_dispatched", "one");
    const complete = action("tool_completed", "one");
    useSessionStore.setState({
      voiceSessionEvents: [final("one", "trace")],
      actionOutcomeEvents: [dispatch],
    });
    const view = render(<ActionFeedbackView />);
    act(() =>
      useSessionStore.setState({ actionOutcomeEvents: [dispatch, complete] }),
    );
    const live = view.container.textContent;
    expect(screen.getByText("Completed")).toBeDefined();
    expect(screen.getByText("Recognition: same phrase")).toBeDefined();
    expect(screen.queryByText(/Approx\./)).toBeNull();
    view.unmount();
    const reopened = render(<ActionFeedbackView />);
    expect(reopened.container.textContent).toBe(live);
    reopened.unmount();
    const replay = render(<ActionFeedbackView />);
    expect(replay.container.textContent).toBe(live);
  });

  it("keeps a recent completion visible when its dispatch is beyond the display limit", () => {
    const dispatches = Array.from({ length: 51 }, (_, i) =>
      action("tool_dispatched", "one", `trace-${i}`),
    );
    const completion = action("tool_completed", "one", "trace-0");
    useSessionStore.setState({ actionOutcomeEvents: dispatches });
    const live = render(<ActionFeedbackView />);
    expect(screen.queryByText("trace: trace-0")).toBeNull();
    act(() =>
      useSessionStore.setState({
        actionOutcomeEvents: [...dispatches, completion],
      }),
    );
    expect(screen.getByText("Completed")).toBeDefined();
    expect(screen.getByText("trace: trace-0")).toBeDefined();
    const rendered = live.container.textContent;
    live.unmount();
    const reopened = render(<ActionFeedbackView />);
    expect(reopened.container.textContent).toBe(rendered);
    reopened.unmount();
    useSessionStore.setState({ actionOutcomeEvents: [] });
    const replay = render(<ActionFeedbackView />);
    act(() =>
      useSessionStore.setState({
        actionOutcomeEvents: [...dispatches, completion],
      }),
    );
    expect(replay.container.textContent).toBe(rendered);
  });

  it("separates sessions, missing identities, conflicts, and orphan terminal events", () => {
    const blocked: ActionOutcomeEvent = {
      kind: "tool_blocked",
      session_id: "one",
      trace_id: "trace",
      intent_id: "intent",
      blocked_reason: "denied",
      observed_at: time,
    };
    useSessionStore.setState({
      voiceSessionEvents: [final("one", "trace"), final("two", "trace")],
      actionOutcomeEvents: [
        blocked,
        action("tool_completed", "two"),
        action("tool_completed", null),
        { ...action("tool_completed", "one"), intent_id: "other" },
      ],
    });
    const { container } = render(<ActionFeedbackView />);
    const rows = container.querySelectorAll(".action-feedback-item");
    expect(rows).toHaveLength(4);
    expect(within(rows[3] as HTMLElement).getByText("Blocked")).toBeDefined();
    expect(screen.getAllByText("Recognition: same phrase")).toHaveLength(2);
    expect(screen.getAllByText("Core action evidence")).toHaveLength(2);
    expect(screen.getByText("Reason: denied")).toBeDefined();
  });

  it("labels only valid distinct-second intervals as approximate", () => {
    useSessionStore.setState({
      actionOutcomeEvents: [
        action("tool_dispatched", "one"),
        action("tool_queued", "one", "trace", "2026-11-23T01:00:03Z"),
      ],
    });
    render(<ActionFeedbackView />);
    expect(screen.getByText(/Approx. 3s between observations/)).toBeDefined();
    expect(screen.getByText("Observed: 2026-11-23T01:00:03Z")).toBeDefined();
  });
});

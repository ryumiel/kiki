import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import CommCard from "../components/overlay/CommCard";
import { ActionFeedbackView } from "../components/views/ActionFeedbackView";
import { useSessionStore } from "../stores/sessionStore";
import { isActionOutcomeEvent } from "../types/ux-events";

afterEach(() => {
  cleanup();
  useSessionStore.setState({ actionOutcomeEvents: [] });
});

describe("queue admission feedback", () => {
  it("shows queued overlay without a sent claim", () => {
    render(
      <CommCard intent="COMMS.ATC_REQUEST_TAXI_TO_RUNWAY" status="queued" />,
    );
    expect(screen.getByText("QUEUED")).toBeDefined();
    expect(screen.queryByText("SENT")).toBeNull();
  });

  it("accepts the queued event and ends pending feedback without claiming completion", () => {
    const shared = {
      session_id: "session",
      trace_id: "queue",
      intent_id: "COMMS.ATC_REQUEST_TAXI_TO_RUNWAY",
    };
    const queued = {
      ...shared,
      kind: "tool_queued" as const,
      observed_at: "2026-10-27T01:00:01Z",
    };
    expect(isActionOutcomeEvent(queued)).toBe(true);
    useSessionStore.setState({
      actionOutcomeEvents: [
        {
          ...shared,
          kind: "tool_dispatched",
          observed_at: "2026-10-27T01:00:00Z",
        },
        queued,
      ],
    });
    render(<ActionFeedbackView />);
    expect(screen.getByText("Queued")).toBeDefined();
    expect(screen.queryByText("Completed")).toBeNull();
    expect(screen.queryByText("In Progress")).toBeNull();
  });

  it.each([
    "COMMAND_QUEUE_FULL",
    "COMMAND_QUEUE_CLOSED",
  ])("shows blocked admission: %s", (reason) => {
    render(
      <CommCard
        intent="COMMS.ATC_REQUEST_TAXI_TO_RUNWAY"
        status="blocked"
        blockedReason={reason}
      />,
    );
    expect(screen.getByText("BLOCKED")).toBeDefined();
    expect(screen.getByText(reason.replace(/_/g, " "))).toBeDefined();
    expect(screen.queryByText("SENT")).toBeNull();
  });
});

import type React from "react";
import { useEffect, useReducer, useRef } from "react";
import { useSessionStore } from "../../stores/sessionStore";
import type {
  ToolBlockedEvent,
  ToolCompletedEvent,
  ToolDispatchedEvent,
  ToolQueuedEvent,
} from "../../types/ux-events";

const MAX_ENTRIES = 50;

interface ActionEntry {
  trace_id: string;
  intent_id: string;
  status: "queued" | "dispatched" | "completed" | "blocked";
  dispatchedAt: number;
  completedAt: number | null;
  blocked_reason: string | null;
}

type ActionState = ActionEntry[];

type ActionAction =
  | { type: "queued"; event: ToolQueuedEvent; now: number }
  | { type: "dispatched"; event: ToolDispatchedEvent; now: number }
  | { type: "completed"; event: ToolCompletedEvent; now: number }
  | { type: "blocked"; event: ToolBlockedEvent; now: number };

function actionReducer(state: ActionState, action: ActionAction): ActionState {
  switch (action.type) {
    case "dispatched": {
      const entry: ActionEntry = {
        trace_id: action.event.trace_id,
        intent_id: action.event.intent_id,
        status: "dispatched",
        dispatchedAt: action.now,
        completedAt: null,
        blocked_reason: null,
      };
      const next = [...state, entry];
      if (next.length > MAX_ENTRIES) next.shift();
      return next;
    }
    case "queued":
    case "completed": {
      return state.map((e) =>
        e.trace_id === action.event.trace_id
          ? { ...e, status: action.type, completedAt: action.now }
          : e,
      );
    }
    case "blocked": {
      return state.map((e) =>
        e.trace_id === action.event.trace_id
          ? {
              ...e,
              status: "blocked" as const,
              completedAt: action.now,
              blocked_reason: action.event.blocked_reason,
            }
          : e,
      );
    }
  }
}

/**
 * View C: Action Feedback — correlates ToolDispatched/Completed/Blocked events
 * by traceId with timing display and status indicators.
 */
export const ActionFeedbackView: React.FC = () => {
  const actionOutcomeEvents = useSessionStore((s) => s.actionOutcomeEvents);
  const [actions, dispatch] = useReducer(actionReducer, []);
  const lastObservedAt = useRef<string>("");

  useEffect(() => {
    const newEvents = actionOutcomeEvents.filter(
      (e) => e.observed_at > lastObservedAt.current,
    );
    if (newEvents.length > 0) {
      lastObservedAt.current = newEvents[newEvents.length - 1].observed_at;
    }

    for (const evt of newEvents) {
      const now = Date.now();
      switch (evt.kind) {
        case "tool_dispatched":
          dispatch({
            type: "dispatched",
            event: evt as ToolDispatchedEvent,
            now,
          });
          break;
        case "tool_queued":
          dispatch({ type: "queued", event: evt, now });
          break;
        case "tool_completed":
          dispatch({
            type: "completed",
            event: evt as ToolCompletedEvent,
            now,
          });
          break;
        case "tool_blocked":
          dispatch({ type: "blocked", event: evt as ToolBlockedEvent, now });
          break;
      }
    }
  }, [actionOutcomeEvents]);

  const formatDuration = (entry: ActionEntry): string => {
    if (entry.completedAt == null) return "in progress...";
    const ms = entry.completedAt - entry.dispatchedAt;
    if (ms < 1000) return `${ms}ms`;
    return `${(ms / 1000).toFixed(1)}s`;
  };

  const statusClass = (status: ActionEntry["status"]): string => {
    switch (status) {
      case "queued":
      case "dispatched":
        return "warning";
      case "completed":
        return "ok";
      case "blocked":
        return "error";
    }
  };

  const statusLabel = (status: ActionEntry["status"]): string => {
    switch (status) {
      case "dispatched":
        return "In Progress";
      case "queued":
        return "Queued";
      case "completed":
        return "Completed";
      case "blocked":
        return "Blocked";
    }
  };

  return (
    <div className="tab-content action-feedback-tab">
      <div className="panel">
        <h2>Action Feed</h2>
        {actions.length === 0 ? (
          <p className="action-feedback-empty">No tool actions yet</p>
        ) : (
          <div className="action-feedback-list">
            {[...actions].reverse().map((entry) => (
              <div key={entry.trace_id} className="action-feedback-item">
                <div className="action-feedback-header">
                  <span
                    className={`action-feedback-status ${statusClass(entry.status)}`}
                  >
                    {statusLabel(entry.status)}
                  </span>
                  <span className="action-feedback-intent">
                    {entry.intent_id}
                  </span>
                  <span className="action-feedback-timing">
                    {formatDuration(entry)}
                  </span>
                </div>
                <div className="action-feedback-detail">
                  <span className="action-feedback-trace">
                    trace: {entry.trace_id}
                  </span>
                  {entry.blocked_reason && (
                    <span className="action-feedback-blocked-reason">
                      Reason: {entry.blocked_reason}
                    </span>
                  )}
                </div>
              </div>
            ))}
          </div>
        )}
      </div>
    </div>
  );
};

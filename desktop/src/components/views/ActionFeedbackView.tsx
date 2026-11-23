import type React from "react";
import { useMemo } from "react";
import { useSessionStore } from "../../stores/sessionStore";
import type {
  ActionOutcomeEvent,
  RecognitionFinalEvent,
} from "../../types/ux-events";

const eventKeys = new WeakMap<object, number>();
let nextEventKey = 0;
function eventKey(event: object): number {
  let key = eventKeys.get(event);
  if (key === undefined) {
    key = nextEventKey++;
    eventKeys.set(event, key);
  }
  return key;
}

interface ActionEntry {
  event: ActionOutcomeEvent;
  first: ActionOutcomeEvent;
  recognition?: RecognitionFinalEvent;
}

function hasIdentity(event: ActionOutcomeEvent): boolean {
  return Boolean(
    event.session_id?.trim() && event.trace_id.trim() && event.intent_id.trim(),
  );
}

function sameIdentity(a: ActionOutcomeEvent, b: ActionOutcomeEvent): boolean {
  return (
    hasIdentity(a) &&
    hasIdentity(b) &&
    a.session_id === b.session_id &&
    a.trace_id === b.trace_id &&
    a.intent_id === b.intent_id
  );
}

function observationTime(value: string): string {
  const date = new Date(value);
  return Number.isNaN(date.getTime())
    ? value || "Unknown"
    : date.toISOString().replace(/\.\d{3}Z$/, "Z");
}

function interval(
  first: ActionOutcomeEvent,
  last: ActionOutcomeEvent,
): string | null {
  if (first === last || !sameIdentity(first, last)) return null;
  const start = Math.floor(Date.parse(first.observed_at) / 1000);
  const end = Math.floor(Date.parse(last.observed_at) / 1000);
  return Number.isFinite(start) && Number.isFinite(end) && end > start
    ? `Approx. ${end - start}s between observations`
    : null;
}

export const ActionFeedbackView: React.FC = () => {
  const events = useSessionStore((s) => s.actionOutcomeEvents);
  const voice = useSessionStore((s) => s.voiceSessionEvents);
  const actions = useMemo(() => {
    const entries: ActionEntry[] = [];
    for (const event of events) {
      const index = entries.findIndex((entry) =>
        sameIdentity(entry.event, event),
      );
      if (index >= 0) {
        const [previous] = entries.splice(index, 1);
        entries.push({ ...previous, event });
      } else {
        entries.push({ event, first: event });
      }
    }
    return entries.slice(-50).map((entry) => ({
      ...entry,
      recognition: hasIdentity(entry.event)
        ? voice.find(
            (candidate): candidate is RecognitionFinalEvent =>
              candidate.kind === "recognition_final" &&
              Boolean(
                candidate.session_id?.trim() &&
                  candidate.trace_id?.trim() &&
                  candidate.intent_id?.trim(),
              ) &&
              candidate.session_id === entry.event.session_id &&
              candidate.trace_id === entry.event.trace_id &&
              candidate.intent_id === entry.event.intent_id,
          )
        : undefined,
    }));
  }, [events, voice]);

  const labels = {
    tool_queued: "Queued",
    tool_dispatched: "In Progress",
    tool_completed: "Completed",
    tool_blocked: "Blocked",
  } as const;
  return (
    <div className="tab-content action-feedback-tab">
      <div className="panel">
        <h2>Action Feed</h2>
        {actions.length === 0 ? (
          <p className="action-feedback-empty">No tool actions yet</p>
        ) : (
          <div className="action-feedback-list">
            {[...actions].reverse().map((entry) => (
              <div key={eventKey(entry.first)} className="action-feedback-item">
                <div className="action-feedback-header">
                  <span
                    className={`action-feedback-status ${entry.event.kind === "tool_blocked" ? "error" : entry.event.kind === "tool_completed" ? "ok" : "warning"}`}
                  >
                    {labels[entry.event.kind]}
                  </span>
                  <span className="action-feedback-intent">
                    {entry.event.intent_id || "Unknown intent"}
                  </span>
                  <span className="action-feedback-timing">
                    Observed: {observationTime(entry.event.observed_at)}
                  </span>
                </div>
                <div className="action-feedback-detail">
                  {entry.recognition && (
                    <span>Recognition: {entry.recognition.raw_transcript}</span>
                  )}
                  {!entry.recognition && <span>Core action evidence</span>}
                  <span className="action-feedback-trace">
                    trace: {entry.event.trace_id || "Unknown"}
                  </span>
                  {interval(entry.first, entry.event) && (
                    <span>
                      First observed: {observationTime(entry.first.observed_at)}{" "}
                      · {interval(entry.first, entry.event)}
                    </span>
                  )}
                  {entry.event.kind === "tool_blocked" && (
                    <span className="action-feedback-blocked-reason">
                      Reason: {entry.event.blocked_reason}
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

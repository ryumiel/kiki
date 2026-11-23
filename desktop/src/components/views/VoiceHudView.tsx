import type React from "react";
import { useEffect, useMemo, useRef, useState } from "react";
import { useSessionStore } from "../../stores/sessionStore";
import type {
  AmbiguousRecipientEvent,
  FallbackEngagedEvent,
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

function observationTime(value: string): string {
  const date = new Date(value);
  return Number.isNaN(date.getTime())
    ? value || "Unknown"
    : date.toISOString().replace(/\.\d{3}Z$/, "Z");
}

/**
 * View A: Voice HUD — real-time PTT feedback, live partial transcripts,
 * recognition results, and fallback indicators.
 */
export const VoiceHudView: React.FC = () => {
  const voiceSessionEvents = useSessionStore((s) => s.voiceSessionEvents);
  const pttSession = useSessionStore((s) => s.pttSession);
  const partialText = useSessionStore((s) => s.partialText);
  const ptt = pttSession;

  // PTT elapsed timer
  const [elapsed, setElapsed] = useState(0);
  const rafRef = useRef<number | null>(null);

  useEffect(() => {
    const startMs = ptt.startMs;
    if (!ptt.active || startMs == null) {
      setElapsed(0);
      if (rafRef.current != null) {
        cancelAnimationFrame(rafRef.current);
        rafRef.current = null;
      }
      return;
    }

    const tick = () => {
      setElapsed(Date.now() - startMs);
      rafRef.current = requestAnimationFrame(tick);
    };
    rafRef.current = requestAnimationFrame(tick);

    return () => {
      if (rafRef.current != null) {
        cancelAnimationFrame(rafRef.current);
        rafRef.current = null;
      }
    };
  }, [ptt.active, ptt.startMs]);

  // Filter recognition finals and fallbacks from voice-session events.
  const recognitionFinals = useMemo(
    () =>
      voiceSessionEvents.filter(
        (e): e is RecognitionFinalEvent => e.kind === "recognition_final",
      ),
    [voiceSessionEvents],
  );
  const fallbacks = useMemo(
    () =>
      voiceSessionEvents.filter(
        (e): e is FallbackEngagedEvent => e.kind === "fallback_engaged",
      ),
    [voiceSessionEvents],
  );

  const ambiguousRecipients = useMemo(
    () =>
      voiceSessionEvents.filter(
        (e): e is AmbiguousRecipientEvent => e.kind === "ambiguous_recipient",
      ),
    [voiceSessionEvents],
  );
  const latestSession =
    [...voiceSessionEvents]
      .reverse()
      .find((event) => event.kind === "ptt_session_begin")?.session_id ??
    [...voiceSessionEvents].reverse().find((event) => event.session_id)
      ?.session_id;
  const latestGuidanceEvent = [...voiceSessionEvents]
    .reverse()
    .find(
      (event) =>
        event.session_id === latestSession &&
        (event.kind === "ambiguous_recipient" ||
          event.kind === "recognition_final"),
    );
  const lastAmbiguous =
    latestGuidanceEvent?.kind === "ambiguous_recipient"
      ? latestGuidanceEvent
      : null;
  const guidanceHistory = ambiguousRecipients.filter(
    (event) => event !== lastAmbiguous,
  );

  const lastFinal = recognitionFinals[recognitionFinals.length - 1] ?? null;
  const lastFallback =
    [...fallbacks]
      .reverse()
      .find((event) => event.session_id === latestSession) ?? null;
  const fallbackHistory = fallbacks.filter((event) => event !== lastFallback);

  const formatMs = (ms: number) => {
    const secs = Math.floor(ms / 1000);
    const tenths = Math.floor((ms % 1000) / 100);
    return `${secs}.${tenths}s`;
  };

  return (
    <div className="tab-content voice-hud-tab">
      {/* PTT Status Banner */}
      <div className="panel">
        <h2>PTT Status</h2>
        <div className="status-grid">
          <div className="status-item">
            <span className="label">State</span>
            <span className={`value ${ptt.active ? "ok" : ""}`}>
              {ptt.active ? "TRANSMITTING" : "Idle"}
            </span>
          </div>
          {ptt.active && (
            <>
              <div className="status-item">
                <span className="label">Channel</span>
                <span className="value">{ptt.channel ?? "—"}</span>
              </div>
              <div className="status-item">
                <span className="label">Duration</span>
                <span className="value">{formatMs(elapsed)}</span>
              </div>
            </>
          )}
        </div>
      </div>

      {/* Live Partial Transcript */}
      <div className="panel">
        <h2>Live Transcript</h2>
        <div className="voice-hud-transcript">
          {partialText ? (
            <p className="voice-hud-partial">{partialText}</p>
          ) : (
            <p className="voice-hud-empty">
              {ptt.active ? "Listening..." : "No active recognition"}
            </p>
          )}
        </div>
      </div>

      {/* Last Recognition Result */}
      <div className="panel">
        <h2>Last Recognition</h2>
        {lastFinal ? (
          <div className="status-grid">
            <div className="status-item">
              <span className="label">Transcript</span>
              <span className="value">{lastFinal.raw_transcript}</span>
            </div>
            <div className="status-item">
              <span className="label">Recipient</span>
              <span className="value">{lastFinal.recipient_class}</span>
            </div>
            <div className="status-item">
              <span className="label">Intent</span>
              <span
                className={`value ${lastFinal.intent_id ? "ok" : "warning"}`}
              >
                {lastFinal.intent_id ?? "None matched"}
              </span>
            </div>
          </div>
        ) : (
          <p className="voice-hud-empty">No recognition results yet</p>
        )}
      </div>

      {/* Fallback Indicator */}
      {lastFallback && (
        <div className="panel">
          <h2>Last Fallback</h2>
          <div className="status-grid">
            <div className="status-item">
              <span className="label">Recipient</span>
              <span className="value">{lastFallback.recipient_class}</span>
            </div>
            <div className="status-item">
              <span className="label">Reason</span>
              <span className="value warning">{lastFallback.reason}</span>
            </div>
          </div>
        </div>
      )}

      {lastAmbiguous && (
        <div className="panel">
          <h2>Ambiguous Recipient</h2>
          <div className="status-grid">
            <div className="status-item">
              <span className="label">Recipient Class</span>
              <span className="value">{lastAmbiguous.recipient_class}</span>
            </div>
            <div className="status-item">
              <span className="label">Candidates</span>
              <span className="value warning">
                {lastAmbiguous.candidates.join(", ")}
              </span>
            </div>
            <div className="status-item">
              <span className="label">Guidance</span>
              <span className="value">Say full callsign to disambiguate</span>
            </div>
          </div>
        </div>
      )}

      {!lastAmbiguous && (
        <p className="voice-hud-empty">No active recipient guidance</p>
      )}
      {(guidanceHistory.length > 0 || fallbackHistory.length > 0) && (
        <div className="panel">
          <h2>Recipient Guidance History</h2>
          {[...fallbackHistory].reverse().map((event) => (
            <div key={eventKey(event)} className="voice-hud-history-item">
              <span>
                {event.recipient_class}: {event.reason}
              </span>
              <span>
                Session: {event.session_id || "Unknown"} · Observed:{" "}
                {observationTime(event.observed_at)}
              </span>
            </div>
          ))}
          {[...guidanceHistory].reverse().map((event) => (
            <div key={eventKey(event)} className="voice-hud-history-item">
              <span>
                {event.recipient_class}: {event.candidates.join(", ")}
              </span>
              <span>
                Session: {event.session_id || "Unknown"} · Observed:{" "}
                {observationTime(event.observed_at)}
              </span>
            </div>
          ))}
        </div>
      )}

      {/* Recognition History */}
      <div className="panel">
        <h2>Recognition History</h2>
        {recognitionFinals.length === 0 ? (
          <p className="voice-hud-empty">No recognition events yet</p>
        ) : (
          <div className="voice-hud-history">
            {[...recognitionFinals]
              .reverse()
              .slice(0, 20)
              .map((evt) => (
                <div
                  key={`${evt.session_id}-${evt.observed_at}`}
                  className="voice-hud-history-item"
                >
                  <span className="voice-hud-history-text">
                    {evt.raw_transcript}
                  </span>
                  <span
                    className={`voice-hud-history-intent ${evt.intent_id ? "ok" : "warning"}`}
                  >
                    {evt.intent_id ?? "no match"}
                  </span>
                </div>
              ))}
          </div>
        )}
      </div>
    </div>
  );
};

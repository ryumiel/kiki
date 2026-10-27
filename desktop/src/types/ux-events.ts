/** Base envelope shared by all frontend-observable session events. */
export interface EventEnvelope {
  kind: string;
  observed_at: string;
}

/** Voice session started. */
export interface VoiceSessionBeginEvent extends EventEnvelope {
  kind: "ptt_session_begin";
  session_id: string;
  channel: string;
  ptt_start_ms: number;
}

/** Voice session ended. */
export interface VoiceSessionEndEvent extends EventEnvelope {
  kind: "ptt_session_end";
  session_id: string;
  channel: string;
  ptt_end_ms: number;
  timed_out: boolean;
  dropped_chunks?: number;
  dropped_16k_chunks?: number;
  release_to_completion_ms?: number;
  latency_budget_exceeded?: boolean;
}

/** High-frequency partial transcript during active recognition. */
export interface RecognitionPartialEvent extends EventEnvelope {
  kind: "recognition_partial";
  session_id: string;
  text: string;
}

/** Final recognised transcript with matched intent info. */
export interface RecognitionFinalEvent extends EventEnvelope {
  kind: "recognition_final";
  session_id: string;
  raw_transcript: string;
  recipient_class: string;
  intent_id?: string | null;
  trace_id?: string | null;
}

/** No intent matched; fallback path engaged. */
export interface FallbackEngagedEvent extends EventEnvelope {
  kind: "fallback_engaged";
  session_id: string;
  recipient_class: string;
  reason: string;
}

/** Recipient stem matched multiple callsigns on frequency. */
export interface AmbiguousRecipientEvent extends EventEnvelope {
  kind: "ambiguous_recipient";
  session_id: string;
  recipient_class: string;
  candidates: string[];
}

export type VoiceSessionEvent =
  | VoiceSessionBeginEvent
  | VoiceSessionEndEvent
  | RecognitionPartialEvent
  | RecognitionFinalEvent
  | FallbackEngagedEvent
  | AmbiguousRecipientEvent;

/** Tool call dispatched for execution. */
export interface ToolDispatchedEvent extends EventEnvelope {
  kind: "tool_dispatched";
  trace_id: string;
  intent_id: string;
  session_id?: string | null;
}

/** Tool call blocked before execution. */
export interface ToolBlockedEvent extends EventEnvelope {
  kind: "tool_blocked";
  trace_id: string;
  intent_id: string;
  blocked_reason: string;
  session_id?: string | null;
}

/** Tool call completed successfully. */
export interface ToolCompletedEvent extends EventEnvelope {
  kind: "tool_completed";
  trace_id: string;
  intent_id: string;
  session_id?: string | null;
}

/** Accepted by the command queue; transport/simulator execution is unconfirmed. */
export interface ToolQueuedEvent extends EventEnvelope {
  kind: "tool_queued";
  trace_id: string;
  intent_id: string;
  session_id?: string | null;
}

export type ActionOutcomeEvent =
  | ToolQueuedEvent
  | ToolDispatchedEvent
  | ToolBlockedEvent
  | ToolCompletedEvent;

/** Audio chunks dropped due to backpressure — voice command may be incomplete. */
export interface AudioBackpressureEvent extends EventEnvelope {
  kind: "audio_backpressure";
  session_id: string;
  delta_dropped_chunks: number;
  delta_dropped_16k_chunks: number;
  delta_dropped_ms: number;
  cumulative_dropped_chunks: number;
  cumulative_dropped_16k_chunks: number;
}

/** Audio capture failed to start or continue. */
export interface AudioCaptureFailedEvent extends EventEnvelope {
  kind: "audio_capture_failed";
  error: string;
}

/** Legacy/system UX events that remain on the shared warning channel. */
export type UxEvent = AudioBackpressureEvent | AudioCaptureFailedEvent;

/** Tauri event channel names. */
export const VOICE_SESSION_CHANNEL = "voice-session" as const;
export const ACTION_OUTCOME_CHANNEL = "action-outcome" as const;
export const UX_EVENT_CHANNEL = "ux-event" as const;

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

function isOptionalString(value: unknown): value is string | null | undefined {
  return value === undefined || value === null || typeof value === "string";
}

function isStringArray(value: unknown): value is string[] {
  return (
    Array.isArray(value) && value.every((item) => typeof item === "string")
  );
}

export function isVoiceSessionEvent(
  value: unknown,
): value is VoiceSessionEvent {
  if (!isObject(value) || typeof value.kind !== "string") {
    return false;
  }

  switch (value.kind) {
    case "ptt_session_begin":
      return (
        typeof value.observed_at === "string" &&
        typeof value.session_id === "string" &&
        typeof value.channel === "string" &&
        typeof value.ptt_start_ms === "number"
      );
    case "ptt_session_end":
      return (
        typeof value.observed_at === "string" &&
        typeof value.session_id === "string" &&
        typeof value.channel === "string" &&
        typeof value.ptt_end_ms === "number" &&
        typeof value.timed_out === "boolean" &&
        (value.dropped_chunks === undefined ||
          typeof value.dropped_chunks === "number") &&
        (value.dropped_16k_chunks === undefined ||
          typeof value.dropped_16k_chunks === "number") &&
        (value.release_to_completion_ms === undefined ||
          typeof value.release_to_completion_ms === "number") &&
        (value.latency_budget_exceeded === undefined ||
          typeof value.latency_budget_exceeded === "boolean")
      );
    case "recognition_partial":
      return (
        typeof value.observed_at === "string" &&
        typeof value.session_id === "string" &&
        typeof value.text === "string"
      );
    case "recognition_final":
      return (
        typeof value.observed_at === "string" &&
        typeof value.session_id === "string" &&
        typeof value.raw_transcript === "string" &&
        typeof value.recipient_class === "string" &&
        isOptionalString(value.intent_id) &&
        isOptionalString(value.trace_id)
      );
    case "fallback_engaged":
      return (
        typeof value.observed_at === "string" &&
        typeof value.session_id === "string" &&
        typeof value.recipient_class === "string" &&
        typeof value.reason === "string"
      );
    case "ambiguous_recipient":
      return (
        typeof value.observed_at === "string" &&
        typeof value.session_id === "string" &&
        typeof value.recipient_class === "string" &&
        isStringArray(value.candidates)
      );
    default:
      return false;
  }
}

export function isActionOutcomeEvent(
  value: unknown,
): value is ActionOutcomeEvent {
  if (!isObject(value) || typeof value.kind !== "string") {
    return false;
  }

  switch (value.kind) {
    case "tool_dispatched":
    case "tool_queued":
    case "tool_completed":
      return (
        typeof value.observed_at === "string" &&
        typeof value.trace_id === "string" &&
        typeof value.intent_id === "string" &&
        isOptionalString(value.session_id)
      );
    case "tool_blocked":
      return (
        typeof value.observed_at === "string" &&
        typeof value.trace_id === "string" &&
        typeof value.intent_id === "string" &&
        typeof value.blocked_reason === "string" &&
        isOptionalString(value.session_id)
      );
    default:
      return false;
  }
}

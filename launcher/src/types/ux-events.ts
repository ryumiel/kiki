/** Base envelope shared by all UX events. */
export interface UxEventEnvelope {
  kind: string;
  observedAt: string;
}

/** High-frequency partial transcript during active recognition. */
export interface RecognitionPartialEvent extends UxEventEnvelope {
  kind: "recognition_partial";
  sessionId: string;
  text: string;
}

/** PTT session started. */
export interface PttSessionBeginEvent extends UxEventEnvelope {
  kind: "ptt_session_begin";
  sessionId: string;
  channel: string;
  pttStartMs: number;
}

/** PTT session ended. */
export interface PttSessionEndEvent extends UxEventEnvelope {
  kind: "ptt_session_end";
  sessionId: string;
  channel: string;
  pttEndMs: number;
  timedOut: boolean;
}

/** Final recognised transcript with matched intent info. */
export interface RecognitionFinalEvent extends UxEventEnvelope {
  kind: "recognition_final";
  sessionId: string;
  rawTranscript: string;
  recipientClass: string;
  intentId?: string | null;
}

/** No intent matched; fallback path engaged. */
export interface FallbackEngagedEvent extends UxEventEnvelope {
  kind: "fallback_engaged";
  sessionId: string;
  recipientClass: string;
  reason: string;
}

/** Tool call dispatched for execution. */
export interface ToolDispatchedEvent extends UxEventEnvelope {
  kind: "tool_dispatched";
  traceId: string;
  intentId: string;
}

/** Tool call blocked before execution. */
export interface ToolBlockedEvent extends UxEventEnvelope {
  kind: "tool_blocked";
  traceId: string;
  intentId: string;
  blockedReason: string;
}

/** Tool call completed successfully. */
export interface ToolCompletedEvent extends UxEventEnvelope {
  kind: "tool_completed";
  traceId: string;
  intentId: string;
}

/** Discriminated union of PTT session events. */
export type PttSessionEvent = PttSessionBeginEvent | PttSessionEndEvent;

/** Discriminated union of all UX action events. */
export type UxEvent =
  | RecognitionFinalEvent
  | FallbackEngagedEvent
  | ToolDispatchedEvent
  | ToolBlockedEvent
  | ToolCompletedEvent;

/** Tauri event channel names. */
export const RECOGNITION_PARTIAL_CHANNEL = "recognition-partial" as const;
export const PTT_SESSION_CHANNEL = "ptt-session" as const;
export const UX_EVENT_CHANNEL = "ux-event" as const;

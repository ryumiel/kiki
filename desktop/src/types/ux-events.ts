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
  /** Total 24 kHz audio chunks dropped during this PTT session. */
  droppedChunks?: number;
  /** Total 16 kHz (Vosk) audio chunks dropped during this PTT session. */
  dropped16kChunks?: number;
  /** Monotonic ms from PTT release to dispatch+UX completion. */
  releaseToCompletionMs?: number;
  /** True when releaseToCompletionMs exceeds the latency budget (200ms). */
  latencyBudgetExceeded?: boolean;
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

/** Recipient stem matched multiple callsigns on frequency. */
export interface AmbiguousRecipientEvent extends UxEventEnvelope {
  kind: "ambiguous_recipient";
  sessionId: string;
  recipientClass: string;
  candidates: string[];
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

/** Audio chunks dropped due to backpressure — voice command may be incomplete. */
export interface AudioBackpressureEvent extends UxEventEnvelope {
  kind: "audio_backpressure";
  sessionId: string;
  /** 24 kHz chunks dropped in the polling interval that triggered this alert. */
  deltaDroppedChunks: number;
  /** 16 kHz (Vosk) chunks dropped in the polling interval that triggered this alert. */
  deltaDropped16kChunks: number;
  /** Recognition-relevant audio loss in ms (deltaDropped16kChunks × 20). */
  deltaDroppedMs: number;
  /** Total 24 kHz chunks dropped since session start. */
  cumulativeDroppedChunks: number;
  /** Total 16 kHz chunks dropped since session start. */
  cumulativeDropped16kChunks: number;
}

/** Discriminated union of PTT session events. */
export type PttSessionEvent = PttSessionBeginEvent | PttSessionEndEvent;

/** Discriminated union of all UX action events. */
export type UxEvent =
  | RecognitionFinalEvent
  | FallbackEngagedEvent
  | AmbiguousRecipientEvent
  | ToolDispatchedEvent
  | ToolBlockedEvent
  | ToolCompletedEvent
  | AudioBackpressureEvent;

/** Tauri event channel names. */
export const RECOGNITION_PARTIAL_CHANNEL = "recognition-partial" as const;
export const PTT_SESSION_CHANNEL = "ptt-session" as const;
export const UX_EVENT_CHANNEL = "ux-event" as const;

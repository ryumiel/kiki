/** Base envelope shared by all UX events. */
export interface UxEventEnvelope {
  kind: string;
  observed_at: string;
}

/** High-frequency partial transcript during active recognition. */
export interface RecognitionPartialEvent extends UxEventEnvelope {
  kind: "recognition_partial";
  session_id: string;
  text: string;
}

/** PTT session started. */
export interface PttSessionBeginEvent extends UxEventEnvelope {
  kind: "ptt_session_begin";
  session_id: string;
  channel: string;
  ptt_start_ms: number;
}

/** PTT session ended. */
export interface PttSessionEndEvent extends UxEventEnvelope {
  kind: "ptt_session_end";
  session_id: string;
  channel: string;
  ptt_end_ms: number;
  timed_out: boolean;
  /** Total 24 kHz audio chunks dropped during this PTT session. */
  dropped_chunks?: number;
  /** Total 16 kHz (Vosk) audio chunks dropped during this PTT session. */
  dropped_16k_chunks?: number;
  /** Monotonic ms from PTT release to dispatch+UX completion. */
  release_to_completion_ms?: number;
  /** True when release_to_completion_ms exceeds the latency budget (200ms). */
  latency_budget_exceeded?: boolean;
}

/** Final recognised transcript with matched intent info. */
export interface RecognitionFinalEvent extends UxEventEnvelope {
  kind: "recognition_final";
  session_id: string;
  raw_transcript: string;
  recipient_class: string;
  intent_id?: string | null;
}

/** No intent matched; fallback path engaged. */
export interface FallbackEngagedEvent extends UxEventEnvelope {
  kind: "fallback_engaged";
  session_id: string;
  recipient_class: string;
  reason: string;
}

/** Recipient stem matched multiple callsigns on frequency. */
export interface AmbiguousRecipientEvent extends UxEventEnvelope {
  kind: "ambiguous_recipient";
  session_id: string;
  recipient_class: string;
  candidates: string[];
}

/** Tool call dispatched for execution. */
export interface ToolDispatchedEvent extends UxEventEnvelope {
  kind: "tool_dispatched";
  trace_id: string;
  intent_id: string;
}

/** Tool call blocked before execution. */
export interface ToolBlockedEvent extends UxEventEnvelope {
  kind: "tool_blocked";
  trace_id: string;
  intent_id: string;
  blocked_reason: string;
}

/** Tool call completed successfully. */
export interface ToolCompletedEvent extends UxEventEnvelope {
  kind: "tool_completed";
  trace_id: string;
  intent_id: string;
}

/** Audio chunks dropped due to backpressure — voice command may be incomplete. */
export interface AudioBackpressureEvent extends UxEventEnvelope {
  kind: "audio_backpressure";
  session_id: string;
  /** 24 kHz chunks dropped in the polling interval that triggered this alert. */
  delta_dropped_chunks: number;
  /** 16 kHz (Vosk) chunks dropped in the polling interval that triggered this alert. */
  delta_dropped_16k_chunks: number;
  /** Recognition-relevant audio loss in ms (delta_dropped_16k_chunks × 20). */
  delta_dropped_ms: number;
  /** Total 24 kHz chunks dropped since session start. */
  cumulative_dropped_chunks: number;
  /** Total 16 kHz chunks dropped since session start. */
  cumulative_dropped_16k_chunks: number;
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

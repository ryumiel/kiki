import { invokeCommand as invoke } from "./invoke";

export type {
  AudioHealthSnapshot,
  CommsRadio,
  MissionContext,
  PlayerInfo,
  RecipientInfo,
  SourceStatus,
  UnifiedState,
} from "../contracts/generated-types";

import type { UnifiedState } from "../contracts/generated-types";

interface HealthResponse {
  status: string;
  version: string;
}

export async function getHealth(): Promise<HealthResponse> {
  return invoke<HealthResponse>("get_core_health");
}

export async function getState(): Promise<UnifiedState> {
  return invoke<UnifiedState>("get_core_state");
}

/**
 * A persisted session event from the JSONL event log.
 *
 * NOTE: Only ToolExecuted and Error events are persisted to JSONL.
 * Voice, PTT, transcript, and agent-status data is available ONLY in the
 * live useSessionStore ring buffer (current session only).
 */
export interface SessionEventRecord {
  timestamp_ms: number;
  kind: "ToolExecuted" | "Error";
  /** ToolExecuted only */
  intent?: string;
  /** ToolExecuted only */
  outcome?: "queued" | "executed" | "blocked" | null;
  blocked_reason?: string | null;
  executed?: boolean;
  /** ToolExecuted only — links to UX events by traceId */
  trace_id?: string | null;
  /** Error only */
  message?: string;
}

/**
 * Query persisted session events from the JSONL event log.
 *
 * @param filter    - Optional kind filter: "ToolExecuted" or "Error"
 * @param search    - Optional case-insensitive text search (intent, message, trace_id)
 * @param offset    - Skip matching events by descending session filename, newest append first within each file (default 0)
 * @param limit     - Max events to return (default 100, capped at 500 server-side)
 * @param sessionId - JSONL filename stem, e.g. '1709654321000-a1b2'. No frontend consumer yet.
 */
export async function getSessionEvents(
  filter?: string,
  search?: string,
  offset?: number,
  limit?: number,
  sessionId?: string,
): Promise<SessionEventRecord[]> {
  return invoke<SessionEventRecord[]>("get_session_events", {
    filter: filter ?? null,
    search: search ?? null,
    offset: offset ?? 0,
    limit: limit ?? 100,
    sessionId: sessionId ?? null,
  });
}

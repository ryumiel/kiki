import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useSessionStore } from "../stores/sessionStore";
import {
  ACTION_OUTCOME_CHANNEL,
  UX_EVENT_CHANNEL,
  VOICE_SESSION_CHANNEL,
} from "../types/ux-events";

type ListenerHandler = (event: { payload: unknown }) => void;

const listeners = new Map<string, ListenerHandler>();
let warnSpy: ReturnType<typeof vi.spyOn>;

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (channel: string, handler: ListenerHandler) => {
    listeners.set(channel, handler);
    return () => {
      listeners.delete(channel);
    };
  }),
}));

function emit(channel: string, payload: unknown) {
  const handler = listeners.get(channel);
  if (!handler) {
    throw new Error(`No listener registered for ${channel}`);
  }
  handler({ payload });
}

beforeEach(() => {
  listeners.clear();
  warnSpy = vi.spyOn(console, "warn").mockImplementation(() => {});
  useSessionStore.setState({
    messages: [],
    rioStatus: "idle",
    voiceSessionEvents: [],
    actionOutcomeEvents: [],
    uxEvents: [],
    pttSession: {
      active: false,
      sessionId: null,
      channel: null,
      startMs: null,
    },
    partialText: "",
  });
});

afterEach(() => {
  listeners.clear();
  warnSpy.mockRestore();
  vi.clearAllMocks();
});

describe("sessionStore", () => {
  it("tracks voice-session state and clears partial text on terminal events", async () => {
    const cleanup = await useSessionStore.getState().initialize();

    emit(VOICE_SESSION_CHANNEL, {
      kind: "ptt_session_begin",
      observed_at: "2026-04-22T10:00:00Z",
      session_id: "sess-1",
      channel: "TX1",
      ptt_start_ms: 100,
    });
    expect(useSessionStore.getState().pttSession).toEqual({
      active: true,
      sessionId: "sess-1",
      channel: "TX1",
      startMs: 100,
    });

    emit(VOICE_SESSION_CHANNEL, {
      kind: "recognition_partial",
      observed_at: "2026-04-22T10:00:01Z",
      session_id: "sess-1",
      text: "request",
    });
    expect(useSessionStore.getState().partialText).toBe("request");

    emit(VOICE_SESSION_CHANNEL, {
      kind: "recognition_final",
      observed_at: "2026-04-22T10:00:02Z",
      session_id: "sess-1",
      raw_transcript: "request takeoff",
      recipient_class: "ATC",
      intent_id: "COMMS.REQUEST_TAKEOFF",
      trace_id: "trace-1",
    });
    expect(useSessionStore.getState().partialText).toBe("");

    emit(VOICE_SESSION_CHANNEL, {
      kind: "ptt_session_end",
      observed_at: "2026-04-22T10:00:03Z",
      session_id: "sess-1",
      channel: "TX1",
      ptt_end_ms: 200,
      timed_out: false,
    });
    expect(useSessionStore.getState().pttSession).toEqual({
      active: false,
      sessionId: "sess-1",
      channel: "TX1",
      startMs: null,
    });
    expect(useSessionStore.getState().voiceSessionEvents).toHaveLength(4);

    cleanup();
  });

  it("stores action-outcome and warning ux events in separate buffers", async () => {
    const cleanup = await useSessionStore.getState().initialize();

    emit(ACTION_OUTCOME_CHANNEL, {
      kind: "tool_dispatched",
      observed_at: "2026-04-22T10:01:00Z",
      trace_id: "trace-2",
      intent_id: "COMMS.REQUEST_TAKEOFF",
      session_id: "sess-2",
    });
    emit(UX_EVENT_CHANNEL, {
      kind: "audio_backpressure",
      observed_at: "2026-04-22T10:01:01Z",
      session_id: "sess-2",
      delta_dropped_chunks: 2,
      delta_dropped_16k_chunks: 2,
      delta_dropped_ms: 40,
      cumulative_dropped_chunks: 2,
      cumulative_dropped_16k_chunks: 2,
    });

    expect(useSessionStore.getState().actionOutcomeEvents).toHaveLength(1);
    expect(useSessionStore.getState().uxEvents).toHaveLength(1);

    cleanup();
  });

  it("ignores malformed voice-session payloads", async () => {
    const cleanup = await useSessionStore.getState().initialize();

    emit(VOICE_SESSION_CHANNEL, {
      kind: "ptt_session_begin",
      observed_at: "2026-04-22T10:00:00Z",
      session_id: "sess-1",
    });

    expect(useSessionStore.getState().voiceSessionEvents).toHaveLength(0);
    expect(useSessionStore.getState().pttSession.active).toBe(false);

    cleanup();
  });

  it("ignores malformed action-outcome payloads", async () => {
    const cleanup = await useSessionStore.getState().initialize();

    emit(ACTION_OUTCOME_CHANNEL, {
      kind: "tool_blocked",
      observed_at: "2026-04-22T10:00:00Z",
      trace_id: "trace-3",
      intent_id: "COMMS.REQUEST_TAKEOFF",
    });

    expect(useSessionStore.getState().actionOutcomeEvents).toHaveLength(0);

    cleanup();
  });
});

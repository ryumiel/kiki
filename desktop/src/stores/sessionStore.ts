import { listen } from "@tauri-apps/api/event";
import { create } from "zustand";
import type { PttSessionState } from "../hooks/usePttSession";
import { pushToRing } from "../lib/ringBuffer";
import type { LogMessage, TranscriptPayload } from "../lib/transcript-dedup";
import {
  getNextMsgId,
  updateTranscriptMessages,
} from "../lib/transcript-dedup";
import type { PttSessionEvent, UxEvent } from "../types/ux-events";
import {
  PTT_SESSION_CHANNEL,
  RECOGNITION_PARTIAL_CHANNEL,
  UX_EVENT_CHANNEL,
} from "../types/ux-events";
import { useToastStore } from "./toastStore";

const MAX_EVENTS = 1000;
const MAX_MESSAGES = 1000;

export interface SessionState {
  // Event stream state
  messages: LogMessage[];
  agentStatus: "idle" | "listening" | "processing" | "responding";
  uxEvents: UxEvent[];
  pttSession: PttSessionState;
  partialText: string;

  // Actions
  initialize: () => Promise<() => void>;
  addMessage: (msg: LogMessage) => void;
}

const INITIAL_PTT_SESSION: PttSessionState = {
  active: false,
  sessionId: null,
  channel: null,
  startMs: null,
};

export const useSessionStore = create<SessionState>((set) => ({
  messages: [],
  agentStatus: "idle",
  uxEvents: [],
  pttSession: INITIAL_PTT_SESSION,
  partialText: "",

  addMessage: (msg: LogMessage) => {
    set((state) => ({
      messages: pushToRing(state.messages, msg, MAX_MESSAGES),
    }));
  },

  initialize: async () => {
    const unlisteners: (() => void)[] = [];

    // overlay-trigger
    const unlistenOverlay = await listen<{
      message: string;
      duration?: number;
    }>("overlay-trigger", (event) => {
      const { message, duration } = event.payload;
      useToastStore
        .getState()
        .addToast({ severity: "info", message, duration });
      set((state) => {
        const newMsg: LogMessage = {
          id: getNextMsgId(),
          timestamp: Date.now(),
          speaker: "System",
          text: message,
          isFinal: true,
        };
        return { messages: pushToRing(state.messages, newMsg, MAX_MESSAGES) };
      });
    });
    unlisteners.push(unlistenOverlay);

    // transcript-event
    const unlistenTranscript = await listen<TranscriptPayload>(
      "transcript-event",
      (event) => {
        set((state) => ({
          messages: updateTranscriptMessages(state.messages, event.payload),
        }));
      },
    );
    unlisteners.push(unlistenTranscript);

    // agent-status
    const unlistenAgentStatus = await listen<{
      state: "idle" | "listening" | "processing" | "responding";
    }>("agent-status", (event) => {
      const { state: agentStatus } = event.payload;
      set((prev) => {
        const updated = [...prev.messages];
        const lastMsg = updated[updated.length - 1];
        if (lastMsg?.isStatus) updated.pop();

        if (agentStatus === "listening") {
          updated.push({
            id: getNextMsgId(),
            timestamp: Date.now(),
            speaker: "System",
            text: "Listening...",
            isFinal: false,
            isStatus: true,
          });
        } else if (agentStatus === "processing") {
          updated.push({
            id: getNextMsgId(),
            timestamp: Date.now(),
            speaker: "Kiki",
            text: "Thinking...",
            isFinal: false,
            isStatus: true,
          });
        } else if (agentStatus === "responding") {
          const currentLast = updated[updated.length - 1];
          if (
            !currentLast ||
            currentLast.speaker !== "Kiki" ||
            currentLast.isStatus
          ) {
            updated.push({
              id: getNextMsgId(),
              timestamp: Date.now(),
              speaker: "Kiki",
              text: "Responding...",
              isFinal: false,
              isStatus: true,
            });
          }
        }

        const trimmed =
          updated.length > MAX_MESSAGES
            ? updated.slice(updated.length - MAX_MESSAGES)
            : updated;
        return { agentStatus, messages: trimmed };
      });
    });
    unlisteners.push(unlistenAgentStatus);

    // ux-event
    const unlistenUxEvent = await listen<UxEvent>(UX_EVENT_CHANNEL, (event) => {
      set((state) => ({
        uxEvents: pushToRing(state.uxEvents, event.payload, MAX_EVENTS),
      }));
    });
    unlisteners.push(unlistenUxEvent);

    // ptt-session
    const unlistenPttSession = await listen<PttSessionEvent>(
      PTT_SESSION_CHANNEL,
      (event) => {
        const payload = event.payload;
        if (payload.kind === "ptt_session_begin") {
          set({
            pttSession: {
              active: true,
              sessionId: payload.sessionId,
              channel: payload.channel,
              startMs: payload.pttStartMs,
            },
          });
        } else if (payload.kind === "ptt_session_end") {
          set({
            pttSession: {
              active: false,
              sessionId: payload.sessionId,
              channel: payload.channel,
              startMs: null,
            },
          });
        }
      },
    );
    unlisteners.push(unlistenPttSession);

    // recognition-partial
    const unlistenPartial = await listen<{ text: string }>(
      RECOGNITION_PARTIAL_CHANNEL,
      (event) => {
        set({ partialText: event.payload.text });
      },
    );
    unlisteners.push(unlistenPartial);

    return () => {
      unlisteners.forEach((u) => {
        u();
      });
    };
  },
}));

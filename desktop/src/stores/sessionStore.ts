import { listen } from "@tauri-apps/api/event";
import { create } from "zustand";
import type { PttSessionState } from "../hooks/usePttSession";
import { pushToRing } from "../lib/ringBuffer";
import type { LogMessage, TranscriptPayload } from "../lib/transcript-dedup";
import {
  getNextMsgId,
  updateTranscriptMessages,
} from "../lib/transcript-dedup";
import type {
  ActionOutcomeEvent,
  UxEvent,
  VoiceSessionEvent,
} from "../types/ux-events";
import {
  ACTION_OUTCOME_CHANNEL,
  isActionOutcomeEvent,
  isVoiceSessionEvent,
  UX_EVENT_CHANNEL,
  VOICE_SESSION_CHANNEL,
} from "../types/ux-events";
import { useToastStore } from "./toastStore";

const MAX_EVENTS = 1000;
const MAX_MESSAGES = 1000;

export interface SessionState {
  messages: LogMessage[];
  rioStatus: "idle" | "listening" | "processing" | "responding";
  voiceSessionEvents: VoiceSessionEvent[];
  actionOutcomeEvents: ActionOutcomeEvent[];
  uxEvents: UxEvent[];
  pttSession: PttSessionState;
  partialText: string;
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
  rioStatus: "idle",
  voiceSessionEvents: [],
  actionOutcomeEvents: [],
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

    const unlistenTranscript = await listen<TranscriptPayload>(
      "transcript-event",
      (event) => {
        set((state) => ({
          messages: updateTranscriptMessages(state.messages, event.payload),
        }));
      },
    );
    unlisteners.push(unlistenTranscript);

    const unlistenRioStatus = await listen<{
      state: "idle" | "listening" | "processing" | "responding";
    }>("rio-status", (event) => {
      const { state: rioStatus } = event.payload;
      set((prev) => {
        const updated = [...prev.messages];
        const lastMsg = updated[updated.length - 1];
        if (lastMsg?.isStatus) {
          updated.pop();
        }

        if (rioStatus === "listening") {
          updated.push({
            id: getNextMsgId(),
            timestamp: Date.now(),
            speaker: "System",
            text: "Listening...",
            isFinal: false,
            isStatus: true,
          });
        } else if (rioStatus === "processing") {
          updated.push({
            id: getNextMsgId(),
            timestamp: Date.now(),
            speaker: "Kiki",
            text: "Thinking...",
            isFinal: false,
            isStatus: true,
          });
        } else if (rioStatus === "responding") {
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
        return { rioStatus, messages: trimmed };
      });
    });
    unlisteners.push(unlistenRioStatus);

    const unlistenUxEvent = await listen<UxEvent>(UX_EVENT_CHANNEL, (event) => {
      set((state) => ({
        uxEvents: pushToRing(state.uxEvents, event.payload, MAX_EVENTS),
      }));
    });
    unlisteners.push(unlistenUxEvent);

    const unlistenVoiceSession = await listen(
      VOICE_SESSION_CHANNEL,
      (event) => {
        if (!isVoiceSessionEvent(event.payload)) {
          console.warn("Ignoring invalid voice-session payload", event.payload);
          return;
        }

        const payload = event.payload;
        set((state) => {
          const nextState: Partial<SessionState> = {
            voiceSessionEvents: pushToRing(
              state.voiceSessionEvents,
              payload,
              MAX_EVENTS,
            ),
          };

          switch (payload.kind) {
            case "ptt_session_begin":
              nextState.pttSession = {
                active: true,
                sessionId: payload.session_id,
                channel: payload.channel,
                startMs: payload.ptt_start_ms,
              };
              nextState.partialText = "";
              break;
            case "ptt_session_end":
              nextState.pttSession = {
                active: false,
                sessionId: payload.session_id,
                channel: payload.channel,
                startMs: null,
              };
              nextState.partialText = "";
              break;
            case "recognition_partial":
              nextState.partialText = payload.text;
              break;
            case "recognition_final":
            case "fallback_engaged":
            case "ambiguous_recipient":
              nextState.partialText = "";
              break;
          }

          return nextState as Partial<SessionState>;
        });
      },
    );
    unlisteners.push(unlistenVoiceSession);

    const unlistenActionOutcome = await listen(
      ACTION_OUTCOME_CHANNEL,
      (event) => {
        if (!isActionOutcomeEvent(event.payload)) {
          console.warn(
            "Ignoring invalid action-outcome payload",
            event.payload,
          );
          return;
        }

        const payload = event.payload;
        set((state) => ({
          actionOutcomeEvents: pushToRing(
            state.actionOutcomeEvents,
            payload,
            MAX_EVENTS,
          ),
        }));
      },
    );
    unlisteners.push(unlistenActionOutcome);

    return () => {
      unlisteners.forEach((u) => {
        u();
      });
    };
  },
}));

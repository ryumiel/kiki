import { listen } from "@tauri-apps/api/event";
import { useEffect, useState } from "react";
import type { VoiceSessionEvent } from "../types/ux-events";
import { VOICE_SESSION_CHANNEL } from "../types/ux-events";

export interface PttSessionState {
  active: boolean;
  sessionId: string | null;
  channel: string | null;
  startMs: number | null;
}

const INITIAL: PttSessionState = {
  active: false,
  sessionId: null,
  channel: null,
  startMs: null,
};

/**
 * Subscribes to the "voice-session" Tauri channel and maintains
 * the current PTT session state (active/inactive).
 */
export function usePttSession(): PttSessionState {
  const [state, setState] = useState<PttSessionState>(INITIAL);

  useEffect(() => {
    let cancelled = false;

    const unlisten = listen<VoiceSessionEvent>(
      VOICE_SESSION_CHANNEL,
      (event) => {
        if (cancelled) return;
        const payload = event.payload;
        if (payload.kind === "ptt_session_begin") {
          setState({
            active: true,
            sessionId: payload.session_id,
            channel: payload.channel,
            startMs: payload.ptt_start_ms,
          });
        } else if (payload.kind === "ptt_session_end") {
          setState({
            active: false,
            sessionId: payload.session_id,
            channel: payload.channel,
            startMs: null,
          });
        }
      },
    );

    return () => {
      cancelled = true;
      unlisten.then((fn) => fn());
    };
  }, []);

  return state;
}

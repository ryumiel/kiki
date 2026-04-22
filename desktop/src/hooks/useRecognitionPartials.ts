import { listen } from "@tauri-apps/api/event";
import { useEffect, useState } from "react";
import type { VoiceSessionEvent } from "../types/ux-events";
import { VOICE_SESSION_CHANNEL } from "../types/ux-events";

/**
 * Subscribes to the "voice-session" Tauri channel and returns
 * the latest partial transcript text string.
 */
export function useRecognitionPartials(): string {
  const [text, setText] = useState<string>("");

  useEffect(() => {
    let cancelled = false;

    const unlisten = listen<VoiceSessionEvent>(
      VOICE_SESSION_CHANNEL,
      (event) => {
        if (cancelled) return;
        if (event.payload.kind === "recognition_partial") {
          setText(event.payload.text);
        } else if (
          event.payload.kind === "ptt_session_end" ||
          event.payload.kind === "recognition_final" ||
          event.payload.kind === "fallback_engaged" ||
          event.payload.kind === "ambiguous_recipient"
        ) {
          setText("");
        }
      },
    );

    return () => {
      cancelled = true;
      unlisten.then((fn) => fn());
    };
  }, []);

  return text;
}

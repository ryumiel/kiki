import { listen } from "@tauri-apps/api/event";
import { useEffect, useState } from "react";
import type { RecognitionPartialEvent } from "../types/ux-events";
import { RECOGNITION_PARTIAL_CHANNEL } from "../types/ux-events";

/**
 * Subscribes to the "recognition-partial" Tauri channel and returns
 * the latest partial transcript text string.
 */
export function useRecognitionPartials(): string {
  const [text, setText] = useState<string>("");

  useEffect(() => {
    let cancelled = false;

    const unlisten = listen<RecognitionPartialEvent>(
      RECOGNITION_PARTIAL_CHANNEL,
      (event) => {
        if (cancelled) return;
        setText(event.payload.text);
      },
    );

    return () => {
      cancelled = true;
      unlisten.then((fn) => fn());
    };
  }, []);

  return text;
}

import { listen } from "@tauri-apps/api/event";
import { useEffect, useState } from "react";
import type { UxEvent } from "../types/ux-events";
import { UX_EVENT_CHANNEL } from "../types/ux-events";

const MAX_EVENTS = 100;

/**
 * Subscribes to the "ux-event" Tauri channel and accumulates events
 * in a ring buffer (max 100). Returns the array of UxEvent items.
 */
export function useUxEvents(): UxEvent[] {
  const [events, setEvents] = useState<UxEvent[]>([]);

  useEffect(() => {
    let cancelled = false;

    const unlisten = listen<UxEvent>(UX_EVENT_CHANNEL, (event) => {
      if (cancelled) return;
      setEvents((prev) =>
        prev.length >= MAX_EVENTS
          ? [...prev.slice(1), event.payload]
          : [...prev, event.payload],
      );
    });

    return () => {
      cancelled = true;
      unlisten.then((fn) => fn());
    };
  }, []);

  return events;
}

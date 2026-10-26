import { listen } from "@tauri-apps/api/event";
import type { AudioStatusSnapshot } from "../contracts/AudioStatusSnapshot";
import { invokeCommand } from "./invoke";

// Subscribe before the initial read. Each instance fences its own delayed work;
// backend revisions prevent an older read replacing a newer native event.
export function observeAudioStatus(
  receive: (value: AudioStatusSnapshot) => void,
  failed: () => void,
): () => void {
  let active = true;
  let sequence = -1;
  let events = 0;
  let invalidEvent = false;
  let unlisten: (() => void) | undefined;
  const accept = (value: AudioStatusSnapshot, initial = false) => {
    if (!active || (initial && invalidEvent)) return;
    if (!value || !Number.isInteger(value.sequence) || value.sequence < 0) {
      invalidEvent = true;
      failed();
      return;
    }
    if (value.sequence <= sequence) return;
    sequence = value.sequence;
    invalidEvent = false;
    receive(value);
  };
  void listen<AudioStatusSnapshot>("audio-status-changed", (event) => {
    events++;
    accept(event.payload);
  })
    .then((stop) => {
      if (!active) {
        stop();
        return;
      }
      unlisten = stop;
      const before = events;
      void invokeCommand<AudioStatusSnapshot>("get_audio_status")
        .then((value) => accept(value, true))
        .catch(() => {
          if (active && events === before) failed();
        });
    })
    .catch(() => {
      if (active) failed();
    });
  return () => {
    active = false;
    unlisten?.();
    unlisten = undefined;
  };
}

import type { AudioHealthPayload } from "../stores/types";

function levelDetail(active: boolean, level: number | undefined): string {
  if (!active) return "Not checked";
  if (level == null) return "Waiting for input level";
  if (level > 0)
    return `Input signal detected (RMS ${(level * 100).toFixed(1)}%)`;
  return "No signal detected";
}

export function readinessAudioChecks(audioHealth: AudioHealthPayload | null) {
  const active = audioHealth?.capture_active ?? false;
  const level = active ? audioHealth?.rms_level : undefined;
  const drops = audioHealth?.dropped_drain_chunks;

  return {
    level,
    levelCheck: {
      label: "Audio Level",
      ok: level != null && level > 0,
      advisory: level == null,
      detail: levelDetail(active, level),
    },
    dropCheck: {
      label: "Audio Drops",
      ok: drops === 0,
      advisory: drops == null,
      detail:
        drops == null
          ? "Unavailable"
          : drops === 0
            ? "No drops"
            : `${drops} chunk(s) dropped`,
    },
  };
}

export interface PlaybackSegment {
  itemId: string;
  contentIndex: number;
  samples: number;
}

export interface PlaybackCheckpoint {
  itemId: string;
  contentIndex: number;
  playedSamples: number;
}

export type PlaybackEvidence =
  | PlaybackCheckpoint
  | number
  | null
  | Promise<number | null>;

export function pcmSamplesToMs(samples: number): number {
  return Math.floor(samples / 24);
}

/** Unknown, mismatched or out-of-range playback cannot preserve history. */
export function playbackEndMs(
  segment: PlaybackSegment | null,
  checkpoint: PlaybackCheckpoint | null,
): number | null {
  if (
    !segment ||
    !checkpoint ||
    segment.itemId !== checkpoint.itemId ||
    segment.contentIndex !== checkpoint.contentIndex ||
    !Number.isSafeInteger(checkpoint.playedSamples) ||
    checkpoint.playedSamples < 0 ||
    checkpoint.playedSamples > segment.samples
  )
    return null;
  return pcmSamplesToMs(checkpoint.playedSamples);
}

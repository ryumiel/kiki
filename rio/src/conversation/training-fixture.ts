import { DeterministicProvider } from "./deterministic";
import type { PrivateAssessment } from "./flight-instructor";
import type { NativeTurnIdentity } from "./provider";
import { DirectorTrainingProvider } from "./training-directed";
import type { SceneDirection } from "./training-scene";

type FixtureTurn = {
  text: string;
  direction: SceneDirection;
  assessment: PrivateAssessment;
};

/** Explicit offline controls for the production Training orchestration. This
 * fixture neither recognizes speech nor decides whether a radio call is correct.
 * Tests supply transcript, Director decision and advisory result independently.
 */
export function createDeterministicTrainingFixture() {
  const instructor = new DeterministicProvider(true);
  let next: FixtureTurn | null = null;
  let current: FixtureTurn | null = null;
  let identity: NativeTurnIdentity | null = null;
  let playback: NativeTurnIdentity | null = null;
  let commits = 0;
  const active = (signal: AbortSignal) => {
    signal.throwIfAborted();
    if (!current) throw new Error("TRAINING_FIXTURE_TURN_NOT_CONFIGURED");
    return current;
  };
  const provider = new DirectorTrainingProvider(
    instructor,
    {
      connect: async () => {},
      observe: (context) => {
        const event = context as { phase?: string; turn?: NativeTurnIdentity };
        if (event.phase === "playback" && event.turn)
          playback = { ...event.turn };
      },
      act: async (_context, signal) => ({ ...active(signal).direction }),
      disconnect: async () => {},
    },
    {
      synthesize: async (_text, _slow, signal) => {
        signal.throwIfAborted();
        return Buffer.alloc(1920, 1);
      },
    },
    {
      connect: async () => {},
      begin: (turn) => {
        identity = { ...turn };
        playback = null;
        current = next;
        next = null;
      },
      append: () => {},
      commit: async (signal) => {
        const turn = active(signal);
        commits++;
        return { text: turn.text, unclear: false };
      },
      discard: async () => {},
      disconnect: async () => {
        current = null;
        next = null;
        playback = null;
      },
    },
    {
      connect: async () => {},
      observe: () => {},
      assess: async (_context, signal) => ({ ...active(signal).assessment }),
      disconnect: async () => {},
    },
  );
  return {
    provider,
    instructor,
    get committedTurns() {
      return commits;
    },
    get currentTurn() {
      return identity ? { ...identity } : null;
    },
    get playbackTurn() {
      return playback ? { ...playback } : null;
    },
    setTurn(
      text: string,
      direction: SceneDirection,
      assessment: PrivateAssessment = {
        summary: "Offline advisory fixture",
        result: "conversation",
      },
    ) {
      next = {
        text,
        direction: { ...direction },
        assessment: { ...assessment },
      };
    },
  };
}

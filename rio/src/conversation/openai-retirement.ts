/** Private metadata-only progression. The adapter owns decoding, clocks and I/O. */
export type AudioIdentity = Readonly<{ itemId: string; contentIndex: number }>;
type Target = Readonly<{
  attachment: string;
  operation: string;
  response: string;
}>;
type Phase =
  | "generating"
  | "completed"
  | "cancel"
  | "zero-truncate"
  | "pending-history"
  | "measured-truncate"
  | "settled"
  | "failed"
  | "closed";
export type RetirementEffect = Readonly<{
  id: string;
  target: Target;
  stage: "cancel" | "zero-truncate" | "measured-truncate";
  kind: "cancel" | "truncate";
  deadline: number;
  audio: AudioIdentity | null;
  playedSamples: number;
}>;
type Receipt = Readonly<{
  id: string;
  response: string;
  deadline: number;
  errorSeen: boolean;
  completed: boolean | null;
}>;
export type RetirementState = Readonly<{
  attachment: string;
  target: Target | null;
  phase: Phase;
  terminal: readonly AudioIdentity[] | null;
  terminalCompleted: boolean | null;
  known: AudioIdentity | null;
  delivered: number;
  effect: RetirementEffect | null;
  deadline: number | null;
  receipts: readonly Receipt[];
}>;
type Event =
  | { type: "start"; target: Target }
  | {
      type: "reserve";
      target: Target;
      effectId: string;
      now: number;
      known: AudioIdentity | null;
      delivered: number;
    }
  | {
      type: "terminal";
      target: Target;
      audio: readonly AudioIdentity[];
      completed: boolean;
    }
  | { type: "private-removed"; target: Target; audio: AudioIdentity }
  | { type: "evidence"; target: Target; audio: AudioIdentity }
  | { type: "complete"; effect: RetirementEffect; now: number }
  | {
      type: "reconcile";
      target: Target;
      audio: AudioIdentity;
      playedSamples: number;
      effectId: string;
      now: number;
    }
  | { type: "expected-error"; eventId: string; now: number }
  | {
      type: "expire";
      target: Target;
      phase: Phase;
      deadline: number | null;
      now: number;
    }
  | { type: "close"; attachment: string };
export const RETIREMENT_ACK_MS = 1000;
const MAX_RECEIPTS = 64;
const fail = (): never => {
  throw new Error("OPENAI_SETUP_FAILED");
};
const sameTarget = (a: Target | null, b: Target) =>
  !!a &&
  a.attachment === b.attachment &&
  a.operation === b.operation &&
  a.response === b.response;
const sameAudio = (a: AudioIdentity, b: AudioIdentity) =>
  a.itemId === b.itemId && a.contentIndex === b.contentIndex;
export const retiring = (state: RetirementState) =>
  ["cancel", "zero-truncate", "pending-history", "measured-truncate"].includes(
    state.phase,
  );
export function createRetirement(attachment: string): RetirementState {
  return {
    attachment,
    target: null,
    phase: "settled",
    terminal: null,
    terminalCompleted: null,
    known: null,
    delivered: 0,
    effect: null,
    deadline: null,
    receipts: [],
  };
}
/** No transition mutates its input; the first terminal owns the history forever. */
export function progressRetirement(
  state: RetirementState,
  event: Event,
): { state: RetirementState; effect: RetirementEffect | null } {
  let next = state;
  let effect: RetirementEffect | null = null;
  const requireTarget = (target: Target) => {
    if (!sameTarget(state.target, target)) fail();
  };
  const validateHistory = (
    terminal: readonly AudioIdentity[],
    known = state.known,
  ) => {
    if (
      terminal.length > 1 ||
      (known && (terminal.length !== 1 || !sameAudio(known, terminal[0])))
    )
      fail();
  };
  const issue = (
    base: RetirementState,
    stage: RetirementEffect["stage"],
    id: string,
    now: number,
    audio: AudioIdentity | null = null,
    playedSamples = 0,
  ) => {
    if (!base.target) return fail();
    effect = {
      id,
      target: base.target,
      stage,
      kind: stage === "cancel" ? "cancel" : "truncate",
      deadline: now + RETIREMENT_ACK_MS,
      audio,
      playedSamples,
    };
    next = { ...base, phase: stage, effect, deadline: effect.deadline };
  };
  const history = (base: RetirementState, id: string, now: number) => {
    if (!base.terminal) return fail();
    if (
      base.terminal.length > 1 ||
      (base.known &&
        (base.terminal.length !== 1 ||
          !sameAudio(base.known, base.terminal[0])))
    ) {
      next = { ...base, phase: "failed", effect: null, deadline: null };
      return;
    }
    if (!base.terminal.length)
      next = { ...base, phase: "settled", effect: null, deadline: null };
    else if (base.delivered === 0)
      issue(base, "zero-truncate", id, now, base.terminal[0]);
    else
      next = {
        ...base,
        phase: "pending-history",
        effect: null,
        deadline: now + RETIREMENT_ACK_MS,
      };
  };
  switch (event.type) {
    case "close":
      if (event.attachment !== state.attachment) break;
      next = {
        ...state,
        phase: "closed",
        effect: null,
        deadline: null,
        receipts: [],
      };
      break;
    case "start":
      if (
        state.phase === "closed" ||
        state.phase === "failed" ||
        retiring(state) ||
        event.target.attachment !== state.attachment
      )
        fail();
      next = {
        ...createRetirement(state.attachment),
        target: { ...event.target },
        phase: "generating",
        receipts: state.receipts,
      };
      break;
    case "private-removed": {
      requireTarget(event.target);
      if (
        state.phase !== "completed" ||
        !state.terminal ||
        state.terminal.length !== 1 ||
        !sameAudio(state.terminal[0], event.audio) ||
        state.effect
      )
        fail();
      next = { ...state, terminal: [], known: null, delivered: 0 };
      break;
    }
    case "reserve": {
      requireTarget(event.target);
      if (state.phase !== "generating" && state.phase !== "completed") fail();
      const receipts = state.receipts.filter((r) => r.deadline > event.now);
      const known = event.known ? { ...event.known } : state.known;
      if (state.known && event.known && !sameAudio(state.known, event.known))
        fail();
      const base = { ...state, known, delivered: event.delivered, receipts };
      if (state.terminal) history(base, event.effectId, event.now);
      else {
        if (receipts.length >= MAX_RECEIPTS) fail();
        issue(
          {
            ...base,
            receipts: [
              ...receipts,
              {
                id: event.effectId,
                response: event.target.response,
                deadline: event.now + RETIREMENT_ACK_MS,
                errorSeen: false,
                completed: null,
              },
            ],
          },
          "cancel",
          event.effectId,
          event.now,
        );
      }
      break;
    }
    case "terminal": {
      requireTarget(event.target);
      if (
        state.phase === "closed" ||
        state.terminal ||
        !["generating", "cancel"].includes(state.phase)
      )
        fail();
      if (state.phase === "generating") validateHistory(event.audio);
      if (state.phase === "generating" && !event.completed) fail();
      const receipts = state.receipts.map((r) => {
        if (r.response !== event.target.response || r.completed !== null)
          return r;
        if (r.errorSeen && !event.completed) fail();
        return { ...r, completed: event.completed };
      });
      next = {
        ...state,
        terminal: event.audio.slice(0, 2).map((a) => ({ ...a })),
        terminalCompleted: event.completed,
        receipts,
        phase: state.phase === "generating" ? "completed" : state.phase,
      };
      break;
    }
    case "evidence":
      requireTarget(event.target);
      if (!retiring(state)) fail();
      if (
        (state.known && !sameAudio(state.known, event.audio)) ||
        (state.terminal &&
          (state.terminal.length !== 1 ||
            !sameAudio(state.terminal[0], event.audio)))
      )
        fail();
      if (!state.known) next = { ...state, known: { ...event.audio } };
      break;
    case "complete": {
      const current = state.effect;
      const received = event.effect;
      if (
        !current ||
        !sameTarget(current.target, received.target) ||
        current.id !== received.id ||
        current.stage !== received.stage ||
        state.phase !== received.stage ||
        current.kind !== received.kind ||
        current.deadline !== received.deadline ||
        current.playedSamples !== received.playedSamples ||
        (current.audio
          ? !received.audio || !sameAudio(current.audio, received.audio)
          : received.audio !== null)
      )
        break;
      if (event.now >= current.deadline) fail();
      if (current.stage === "cancel")
        history(state, `${current.id}:zero`, event.now);
      else next = { ...state, phase: "settled", effect: null, deadline: null };
      break;
    }
    case "reconcile":
      requireTarget(event.target);
      if (
        state.phase !== "pending-history" ||
        state.deadline === null ||
        event.now >= state.deadline ||
        state.terminal?.length !== 1 ||
        !sameAudio(state.terminal[0], event.audio) ||
        !Number.isSafeInteger(event.playedSamples) ||
        event.playedSamples < 0 ||
        event.playedSamples > state.delivered
      )
        return fail();
      issue(
        state,
        "measured-truncate",
        event.effectId,
        event.now,
        state.terminal[0],
        event.playedSamples,
      );
      break;
    case "expected-error": {
      const receipt = state.receipts.find(
        (r) => r.id === event.eventId && r.deadline > event.now,
      );
      if (
        !receipt ||
        receipt.errorSeen ||
        receipt.completed === false ||
        state.phase === "closed"
      )
        fail();
      next = {
        ...state,
        receipts: state.receipts
          .filter((r) => r.deadline > event.now)
          .map((r) => (r === receipt ? { ...r, errorSeen: true } : r)),
      };
      break;
    }
    case "expire":
      if (
        !sameTarget(state.target, event.target) ||
        state.phase !== event.phase ||
        state.deadline !== event.deadline
      )
        break;
      if (state.deadline !== null && event.now >= state.deadline) fail();
      break;
  }
  return { state: next, effect };
}

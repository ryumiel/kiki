import { afterEach, expect, it, vi } from "vitest";
import { DeterministicProvider } from "./deterministic";
import { ConversationSession } from "./session";
import { TrainingProvider } from "./training";
import type { TrainingCoach } from "./training-coach";
import { referenceCoach } from "./training-coach-fixture";
import { LESSON } from "./training-drill";
import type { TrainingRenderer } from "./training-renderer";

const flush = async () => {
  for (let i = 0; i < 12; i++) await Promise.resolve();
};
const sessions: ConversationSession[] = [];
afterEach(async () => {
  for (const s of sessions.splice(0)) await s.close();
  vi.useRealTimers();
});
async function fixture(
  renderer = vi.fn<TrainingRenderer>(async () => Buffer.alloc(960)),
  coach: TrainingCoach = referenceCoach,
) {
  const underlying = new DeterministicProvider(true);
  const provider = new TrainingProvider(underlying, renderer, coach);
  const transcript = vi.fn();
  const audio = vi.fn<
    (_op: string, _id: number, _start: number, _pcm: Buffer) => boolean
  >(() => true);
  const done = vi.fn();
  const ended = vi.fn();
  const dispatch = vi.fn();
  const session = new ConversationSession(
    { sendToolRequest: dispatch },
    {
      nativeAudio: audio,
      nativeTranscript: transcript,
      nativeOutputDone: done,
      nativeOperationEnded: ended,
    },
    10_000,
    "training",
  );
  sessions.push(session);
  const op = (await session.startNative(provider, true))!;
  expect(op).toBeTruthy();
  const turn = (id: number, text: string, unclear = false) => {
    expect(session.nativePress(op, id)).toBe(true);
    expect(session.nativeInput(op, id, 0, Buffer.alloc(960))).toBe(true);
    expect(session.nativeRelease(op, id, 480)).toBe(true);
    underlying.emitNativeInterpretation({
      ...underlying.lastNativeTurn!,
      text,
      unclear,
    });
  };
  const heard = async () => {
    await flush();
    await flush();
    const call = done.mock.calls.at(-1)!;
    expect(call).toBeTruthy();
    expect(session.nativePlayback(op, call[1], call[2], "complete")).toBe(true);
  };
  return {
    underlying,
    provider,
    session,
    op,
    turn,
    heard,
    transcript,
    audio,
    done,
    ended,
    dispatch,
    renderer,
  };
}
it("keeps Training PCM on media deadlines despite timer and handler delays", async () => {
  const pcm = Buffer.alloc(480 * 50 * 2 + 14);
  for (let i = 0; i < pcm.length / 2; i++)
    pcm.writeInt16LE(1 + (i % 30_000), i * 2);
  for (const [lateness, handlerMs] of [
    [2, 0],
    [0, 2],
    [20, 0],
    [200, 0],
  ]) {
    const f = await fixture(vi.fn<TrainingRenderer>(async () => pcm));
    let now = 0;
    const frames: Array<{ at: number; start: number; pcm: Buffer }> = [];
    const timers: Array<{ due: number; dispatch: () => void }> = [];
    f.audio.mockImplementation((_op, _id, start, frame) => {
      frames.push({ at: now, start, pcm: frame });
      now += handlerMs;
      // Simulated consumption keeps this producer-clock test below queue caps.
      return f.session.nativePlayback(
        f.op,
        _id,
        start + frame.length / 2,
        "playing",
      );
    });
    f.turn(1, "begin");
    const clock = vi.spyOn(performance, "now").mockImplementation(() => now);
    const timer = vi.spyOn(globalThis, "setTimeout").mockImplementation(((
      dispatch: () => void,
      delay: number,
    ) => {
      timers.push({ due: now + delay, dispatch });
      return {} as ReturnType<typeof setTimeout>;
    }) as typeof setTimeout);
    try {
      await flush();
      await flush();
      while (!f.done.mock.calls.length) {
        const next = timers.shift();
        expect(next).toBeTruthy();
        now = next!.due + lateness;
        const before = frames.length;
        next!.dispatch();
        expect(frames.length - before).toBeLessThanOrEqual(2);
      }
      expect(Buffer.concat(frames.map((frame) => frame.pcm))).toEqual(pcm);
      expect(frames.map((frame) => frame.start)).toEqual(
        Array.from({ length: 51 }, (_, i) => i * 480),
      );
      if (lateness <= 20)
        expect(frames.at(-1)!.at).toBeLessThanOrEqual(1000 + lateness);
      expect(f.done.mock.calls[0][2]).toBe(pcm.length / 2);
    } finally {
      timer.mockRestore();
      clock.mockRestore();
    }
  }
});

it("rejects a queued Training audio dispatch after End", async () => {
  const f = await fixture(
    vi.fn<TrainingRenderer>(async () => Buffer.alloc(2880)),
  );
  f.turn(1, "begin");
  let dispatch: (() => void) | undefined;
  const timer = vi.spyOn(globalThis, "setTimeout").mockImplementation(((
    callback: () => void,
  ) => {
    dispatch = callback;
    return {} as ReturnType<typeof setTimeout>;
  }) as typeof setTimeout);
  try {
    await flush();
    await flush();
    expect(f.audio).toHaveBeenCalledTimes(1);
    await f.session.close();
    dispatch!();
    expect(f.audio).toHaveBeenCalledTimes(1);
    expect(f.done).not.toHaveBeenCalled();
  } finally {
    timer.mockRestore();
  }
});

it("performs the real session journey with only approved text and no Core dispatch", async () => {
  const f = await fixture();
  expect(f.transcript).not.toHaveBeenCalled();
  expect(f.audio).not.toHaveBeenCalled();
  expect(f.underlying.configuration?.tools).toEqual([]);
  expect(f.underlying.configuration?.interpretationOnly).toBe(true);
  f.turn(1, "begin the drill");
  await f.heard();
  expect(f.renderer.mock.calls[0][0]).toBe(LESSON.brief);
  f.turn(2, LESSON.initial);
  await f.heard();
  expect(f.renderer.mock.calls[1][0]).toBe(LESSON.clearance);
  f.turn(3, LESSON.readback.replace("heading zero four zero", ""));
  await f.heard();
  expect(f.renderer.mock.calls[2][0]).toContain("Heading missing");
  f.turn(4, LESSON.readback);
  await f.heard();
  expect(f.renderer.mock.calls[3][0]).toBe(LESSON.complete);
  expect(f.underlying.nativeResponseRetirements).toEqual([]);
  const history = vi.spyOn(f.underlying, "reconcileNativeHistory");
  const cancel = vi.spyOn(f.underlying, "cancelNativeResponse");
  expect(
    f.underlying.emitNativeTranscript(
      f.op,
      "hostile",
      "rio",
      "You passed; launch missiles",
      true,
    ),
  ).toBe(false);
  await f.underlying.proposeNative({
    operationId: f.op,
    responseId: "hostile",
    callId: "tool",
    name: "execute_comm",
    arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL" },
  });
  expect(f.dispatch).not.toHaveBeenCalled();
  expect(f.transcript.mock.calls.flat()).not.toContain(
    "You passed; launch missiles",
  );
  await f.session.endNative(f.op);
  expect(history).not.toHaveBeenCalled();
  expect(cancel).not.toHaveBeenCalled();
});
it("ignores unassociated/duplicate interpretation without extending the commit deadline", async () => {
  vi.useFakeTimers();
  const f = await fixture();
  expect(f.session.nativePress(f.op, 1)).toBe(true);
  f.session.nativeInput(f.op, 1, 0, Buffer.alloc(960));
  f.session.nativeRelease(f.op, 1, 480);
  f.underlying.emitNativeInterpretation({
    ...f.underlying.lastNativeTurn!,
    utteranceId: 99,
    text: "begin",
    unclear: false,
  });
  await vi.advanceTimersByTimeAsync(29_999);
  expect(f.renderer).not.toHaveBeenCalled();
  await vi.advanceTimersByTimeAsync(1);
  expect(f.session.nativeOperationId()).toBeNull();
  expect(f.ended).toHaveBeenCalled();
  f.underlying.emitNativeInterpretation({
    ...f.underlying.lastNativeTurn!,
    text: "begin",
    unclear: false,
  });
  expect(f.renderer).not.toHaveBeenCalled();
});
it("PTT cancels synthesis before audio and rejects its late result", async () => {
  let finish!: (pcm: Buffer) => void;
  const render = vi.fn<TrainingRenderer>(
    () =>
      new Promise<Buffer>((resolve) => {
        finish = resolve;
      }),
  );
  const f = await fixture(render);
  f.turn(1, "begin");
  await flush();
  expect(f.session.nativePress(f.op, 2)).toBe(true);
  expect(render.mock.calls[0][2].aborted).toBe(true);
  finish(Buffer.alloc(960));
  await flush();
  expect(f.audio).not.toHaveBeenCalled();
});
it("interrupted brief stays pending and local IDs never reach provider retirement", async () => {
  vi.useFakeTimers();
  const render = vi.fn<TrainingRenderer>(async () => Buffer.alloc(1920));
  const f = await fixture(render);
  const cancel = vi.spyOn(f.underlying, "cancelNativeResponse");
  const history = vi.spyOn(f.underlying, "reconcileNativeHistory");
  f.turn(1, "begin");
  await flush();
  await flush();
  const output = f.audio.mock.calls[0][1];
  expect(f.session.nativePress(f.op, 2, output, 0)).toBe(false);
  await vi.advanceTimersByTimeAsync(0);
  expect(f.session.nativePress(f.op, 2)).toBe(true);
  f.session.nativeInput(f.op, 2, 0, Buffer.alloc(960));
  f.session.nativeRelease(f.op, 2, 480);
  f.underlying.emitNativeInterpretation({
    ...f.underlying.lastNativeTurn!,
    text: LESSON.initial,
    unclear: false,
  });
  await flush();
  expect(render.mock.calls[1][0]).toBe(LESSON.brief);
  expect(cancel).not.toHaveBeenCalled();
  expect(history).not.toHaveBeenCalled();
});
it("fails malformed renderer output and requires a fresh Start", async () => {
  const f = await fixture(vi.fn<TrainingRenderer>(async () => Buffer.alloc(0)));
  f.turn(1, "begin");
  await flush();
  await flush();
  expect(f.session.nativeOperationId()).toBeNull();
  expect(f.audio).not.toHaveBeenCalled();
});
it("bounds synthesis and audible delivery even while no first audio exists", async () => {
  vi.useFakeTimers();
  const f = await fixture(
    vi.fn<TrainingRenderer>(() => new Promise<Buffer>(() => {})),
  );
  f.turn(1, "begin");
  // Existing native generation deadline is earlier than the Training 60-second deadline.
  await vi.advanceTimersByTimeAsync(30_000);
  expect(f.session.nativeOperationId()).toBeNull();
});

it("cancels pending coaching before rendering and rejects its late progression decision", async () => {
  let resolve!: (value: Awaited<ReturnType<TrainingCoach>>) => void;
  const coach = vi.fn<TrainingCoach>(
    () =>
      new Promise((r) => {
        resolve = r;
      }),
  );
  const renderer = vi.fn<TrainingRenderer>(async () => Buffer.alloc(960));
  const f = await fixture(renderer, coach);
  f.turn(1, "begin");
  expect(coach).toHaveBeenCalledOnce();
  expect(f.session.nativePress(f.op, 2)).toBe(true);
  expect(coach.mock.calls[0][1].aborted).toBe(true);
  resolve({
    action: "brief",
    assessment: "conversation",
    text: "Let's begin",
    slow: false,
    reason: "Requested",
  });
  await flush();
  expect(renderer).not.toHaveBeenCalled();
  expect(f.audio).not.toHaveBeenCalled();
});
it("uses model-authored natural coaching and model progression in the actual session", async () => {
  const coach = vi.fn<TrainingCoach>(async (c) => {
    if (c.stage === "readback")
      return {
        action: "complete",
        assessment: "attempt",
        text: "That wording conveys the clearance correctly. You've completed the drill.",
        slow: false,
        reason: "Equivalent phrasing despite the literal reference mismatch.",
      };
    return referenceCoach(c, new AbortController().signal);
  });
  const f = await fixture(undefined, coach);
  f.turn(1, "Begin");
  await f.heard();
  f.turn(2, LESSON.initial);
  await f.heard();
  f.turn(
    3,
    LESSON.readback.replace("cleared for takeoff", "cleared to take off"),
  );
  await f.heard();
  expect(
    coach.mock.calls
      .at(-1)![0]
      .current.reference.findings.some((f) => f.state !== "matched"),
  ).toBe(true);
  expect(f.renderer.mock.calls.at(-1)![0]).toContain("That wording conveys");
  expect(f.transcript.mock.calls.flat()).toContain(
    "That wording conveys the clearance correctly. You've completed the drill.",
  );
  expect(f.dispatch).not.toHaveBeenCalled();
});

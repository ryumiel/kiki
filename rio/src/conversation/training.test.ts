import { afterEach, expect, it, vi } from "vitest";
import { DeterministicProvider } from "./deterministic";
import { ConversationSession } from "./session";
import { TrainingProvider } from "./training";
import { LESSON } from "./training-drill";
import {
  renderTraining,
  type TrainingRenderer,
  trainingPcm,
} from "./training-renderer";

const sessions: ConversationSession[] = [];
afterEach(async () => {
  for (const s of sessions.splice(0)) await s.close();
  vi.useRealTimers();
});
async function fixture(
  renderer = vi.fn<TrainingRenderer>(async () => Buffer.alloc(960)),
) {
  const underlying = new DeterministicProvider(true);
  const provider = new TrainingProvider(underlying, renderer);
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
    await Promise.resolve();
    await Promise.resolve();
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
      await Promise.resolve();
      await Promise.resolve();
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
    await Promise.resolve();
    await Promise.resolve();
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
  expect(f.session.nativePress(f.op, 2)).toBe(true);
  expect(render.mock.calls[0][2].aborted).toBe(true);
  finish(Buffer.alloc(960));
  await Promise.resolve();
  expect(f.audio).not.toHaveBeenCalled();
});
it("interrupted brief stays pending and local IDs never reach provider retirement", async () => {
  vi.useFakeTimers();
  const render = vi.fn<TrainingRenderer>(async () => Buffer.alloc(1920));
  const f = await fixture(render);
  const cancel = vi.spyOn(f.underlying, "cancelNativeResponse");
  const history = vi.spyOn(f.underlying, "reconcileNativeHistory");
  f.turn(1, "begin");
  await Promise.resolve();
  await Promise.resolve();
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
  await Promise.resolve();
  expect(render.mock.calls[1][0]).toBe(LESSON.brief);
  expect(cancel).not.toHaveBeenCalled();
  expect(history).not.toHaveBeenCalled();
});
it("fails malformed renderer output and requires a fresh Start", async () => {
  const f = await fixture(vi.fn<TrainingRenderer>(async () => Buffer.alloc(0)));
  f.turn(1, "begin");
  await Promise.resolve();
  await Promise.resolve();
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
function wav(pcm = Buffer.alloc(960)) {
  const b = Buffer.alloc(44 + pcm.length);
  b.write("RIFF");
  b.writeUInt32LE(b.length - 8, 4);
  b.write("WAVEfmt ", 8);
  b.writeUInt32LE(16, 16);
  b.writeUInt16LE(1, 20);
  b.writeUInt16LE(1, 22);
  b.writeUInt32LE(24000, 24);
  b.writeUInt32LE(48000, 28);
  b.writeUInt16LE(2, 32);
  b.writeUInt16LE(16, 34);
  b.write("data", 36);
  b.writeUInt32LE(pcm.length, 40);
  pcm.copy(b, 44);
  return b;
}
it("validates actual PCM metadata, size, and nonempty audio", () => {
  expect(trainingPcm(wav())).toEqual(Buffer.alloc(960));
  for (const offset of [20, 22, 24, 28, 32, 34]) {
    const b = wav();
    b.writeUInt16LE(9, offset);
    expect(() => trainingPcm(b)).toThrow();
  }
  expect(() => trainingPcm(wav(Buffer.alloc(0)))).toThrow();
  expect(() => trainingPcm(wav().subarray(0, 45))).toThrow();
});
it.skipIf(process.platform !== "darwin")(
  "synthesizes safe plain data and supports abort using actual Samantha",
  async () => {
    const pcm = await renderTraining(
      "Gunfighter One One [[slnc 999999]] heading zero four zero.",
      false,
      new AbortController().signal,
    );
    expect(pcm.length).toBeGreaterThan(0);
    const a = new AbortController();
    const speech = renderTraining(
      "Runway three one left. ".repeat(80),
      true,
      a.signal,
    );
    a.abort();
    await expect(speech).rejects.toThrow();
  },
);

import { afterEach, expect, it, vi } from "vitest";
import { DeterministicProvider } from "./deterministic";
import type { PrivateAssessment } from "./flight-instructor";
import type { NativeTurnIdentity } from "./provider";
import { ConversationSession } from "./session";
import { DirectorTrainingProvider } from "./training-directed";
import { LESSON } from "./training-drill";
import type { SceneDirection } from "./training-scene";

const sessions: ConversationSession[] = [];
afterEach(async () => {
  for (const session of sessions.splice(0)) await session.close();
});
const deferred = <T>() => {
  let resolve!: (value: T) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<T>((a, b) => {
    resolve = a;
    reject = b;
  });
  return { promise, resolve, reject };
};
async function fixture(privateSetup: () => Promise<void> = async () => {}) {
  const base = new DeterministicProvider(true);
  let partial: (text: string) => void = () => {};
  let text = "Begin the drill";
  let direction: SceneDirection = {
    action: "brief",
    speaker: "instructor",
    context: "Brief the learner",
    dialogue: "",
    slow: false,
  };
  let transcriberHealth: (ready: boolean) => void = () => {};
  let directorHealth: (ready: boolean) => void = () => {};
  const transcriber = {
    onHealth: vi.fn((callback: (ready: boolean) => void) => {
      transcriberHealth = callback;
    }),
    connect: vi.fn(async () => {}),
    begin: vi.fn(
      (_turn: NativeTurnIdentity, callback: (text: string) => void) => {
        partial = callback;
      },
    ),
    append: vi.fn(),
    commit: vi.fn(async (_signal: AbortSignal) => ({ text, unclear: false })),
    discard: vi.fn(async () => {}),
    disconnect: vi.fn(async () => {}),
  };
  const director = {
    onHealth: vi.fn((callback: (ready: boolean) => void) => {
      directorHealth = callback;
    }),
    connect: vi.fn(async () => {}),
    observe: vi.fn(),
    act: vi.fn(async (_context: unknown, _signal: AbortSignal) => direction),
    disconnect: vi.fn(async () => {}),
  };
  const assessor = {
    connect: vi.fn(privateSetup),
    observe: vi.fn(),
    assess: vi.fn(
      async (
        _context: unknown,
        _signal: AbortSignal,
      ): Promise<PrivateAssessment> => ({
        summary: "private judgment",
        result: "conversation",
      }),
    ),
    disconnect: vi.fn(async () => {}),
  };
  const voice = {
    synthesize: vi.fn(
      async (
        _text: string,
        _slow: boolean,
        _signal: AbortSignal,
      ): Promise<Buffer> => Buffer.alloc(960, 2),
    ),
  };
  const provider = new DirectorTrainingProvider(
    base,
    director,
    voice,
    transcriber,
    assessor,
  );
  const audio = vi.fn(
    (_op: string, _output: number, _start: number, _pcm: Buffer) => true,
  );
  const done = vi.fn();
  const transcript = vi.fn();
  const dispatch = vi.fn();
  const session = new ConversationSession(
    { sendToolRequest: dispatch },
    {
      nativeAudio: audio,
      nativeOutputDone: done,
      nativeTranscript: transcript,
    },
    10000,
    "training",
  );
  sessions.push(session);
  const op = (await session.startNative(provider, true))!;
  expect(op).toBeTruthy();
  let utterance = 0;
  let response = 0;
  const capture = (silent = false) => {
    expect(session.nativePress(op, ++utterance)).toBe(true);
    expect(
      session.nativeInput(op, utterance, 0, Buffer.alloc(960, silent ? 0 : 1)),
    ).toBe(true);
  };
  const release = () => {
    expect(session.nativeRelease(op, utterance, 480)).toBe(true);
  };
  const say = (spoken = LESSON.brief, heard = true) => {
    const id = `instructor-${++response}`;
    expect(base.emitNativeResponse(op, id)).toBe(true);
    expect(base.emitNativeTranscript(op, id, "rio", spoken, true)).toBe(true);
    expect(
      base.emitNativeAudio(op, id, `item-${response}`, 0, 0, Buffer.alloc(960)),
    ).toBe(true);
    expect(
      base.emitNativeGenerationDone(op, id, {
        itemId: `item-${response}`,
        contentIndex: 0,
        finalSamples: 480,
      }),
    ).toBe(true);
    expect(base.emitNativeOutputDone(op, id, 480)).toBe(true);
    if (heard)
      expect(
        session.nativePlayback(op, done.mock.calls.at(-1)![1], 480, "complete"),
      ).toBe(true);
  };
  const brief = async () => {
    capture();
    release();
    await vi.waitFor(() => expect(base.nativeTexts).toHaveLength(1));
    say();
  };
  return {
    base,
    provider,
    transcriber,
    director,
    assessor,
    voice,
    session,
    op,
    audio,
    done,
    transcript,
    dispatch,
    capture,
    release,
    say,
    brief,
    partial: (v: string) => partial(v),
    failDirector: () => directorHealth(false),
    failTranscriber: () => transcriberHealth(false),
    setText: (v: string) => {
      text = v;
    },
    setDirection: (v: SceneDirection) => {
      direction = v;
    },
  };
}
const clearance: SceneDirection = {
  action: "clearance",
  speaker: "tower",
  context: "",
  dialogue: LESSON.clearance,
  slow: false,
};
it("streams capture to ASR, shares provisional context without requesting a response, then uses final text", async () => {
  const f = await fixture();
  f.capture();
  f.partial("Begin");
  f.partial("Begin the");
  expect(f.transcriber.append).toHaveBeenCalledTimes(1);
  expect(f.base.nativeInput).toHaveLength(0);
  expect(f.base.nativeCommits).toBe(0);
  expect(f.director.act).not.toHaveBeenCalled();
  expect(f.assessor.assess).not.toHaveBeenCalled();
  expect(f.director.observe.mock.calls.at(-1)![0]).toMatchObject({
    provisional: true,
    text: "Begin",
  });
  expect(f.transcript.mock.calls.filter((c) => c[1] === "pilot")).toHaveLength(
    2,
  );
  f.release();
  await vi.waitFor(() =>
    expect(f.base.nativeTexts).toEqual(["Begin the drill"]),
  );
  expect(f.director.act.mock.calls[0][0]).toMatchObject({
    phase: "released",
    finalTranscript: { text: "Begin the drill" },
  });
  expect(f.base.configuration?.tools).toEqual([]);
  expect(f.dispatch).not.toHaveBeenCalled();
});
it("publishes tower audio without a private assessment response or native Instructor response", async () => {
  const f = await fixture();
  await f.brief();
  const assessment = deferred<PrivateAssessment>();
  f.assessor.assess.mockReturnValue(assessment.promise);
  f.setText(
    "Navy Fallon Tower Gunfighter11 holding short runway31left ready to depart",
  );
  f.setDirection(clearance);
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.done).toHaveBeenCalledTimes(2));
  expect(f.base.nativeTexts).toHaveLength(1);
  expect(f.voice.synthesize).toHaveBeenCalledWith(
    LESSON.clearance,
    false,
    expect.any(AbortSignal),
  );
  expect(f.audio.mock.calls.at(-1)![3]).toEqual(Buffer.alloc(960, 2));
  expect(
    f.session.nativePlayback(
      f.op,
      f.done.mock.calls.at(-1)![1],
      480,
      "complete",
    ),
  ).toBe(true);
  assessment.resolve({
    summary: "Advisory disagrees",
    result: "needs_practice",
  });
  await Promise.resolve();
  await Promise.resolve();
  f.setText(
    "Gunfighter11 runway31left cleared to take off heading040 departure360.2",
  );
  f.setDirection({
    action: "complete",
    speaker: "tower",
    context: "",
    dialogue: "Gunfighter One One, readback correct. Drill complete.",
    slow: false,
  });
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.director.act).toHaveBeenCalledTimes(3));
  expect(f.director.act.mock.calls.at(-1)![0]).toMatchObject({
    scene: { stage: "readback", pending: null },
  });
  expect(JSON.stringify(f.director.act.mock.calls.at(-1)![0])).not.toContain(
    "Advisory disagrees",
  );
});
it("private setup and assessment failures do not block or disconnect tower", async () => {
  const f = await fixture();
  await f.brief();
  f.assessor.assess.mockRejectedValue(new Error("unavailable"));
  f.setDirection(clearance);
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.done).toHaveBeenCalledTimes(2));
  expect(f.base.getStatus().state).toBe("connected");
  expect(f.dispatch).not.toHaveBeenCalled();
});
it("rejects late Director and private results after End and fresh Start", async () => {
  const f = await fixture();
  const result = deferred<SceneDirection>();
  f.director.act.mockReturnValueOnce(result.promise);
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.director.act).toHaveBeenCalledTimes(1));
  await f.session.endNative(f.op);
  const op2 = await f.session.startNative(f.provider, true);
  expect(op2).toBeTruthy();
  result.resolve(clearance);
  await Promise.resolve();
  await Promise.resolve();
  expect(f.voice.synthesize).not.toHaveBeenCalled();
  expect(f.base.nativeTexts).toHaveLength(0);
  expect(f.director.observe.mock.calls.at(-1)![0]).toMatchObject({
    phase: "startup",
    scene: { stage: "initial", pending: "brief" },
  });
});
it("pending Director cancellation waits ASR discard before another capture", async () => {
  const f = await fixture();
  const result = deferred<SceneDirection>();
  const clear = deferred<void>();
  f.director.act.mockReturnValueOnce(result.promise);
  f.transcriber.discard.mockReturnValueOnce(clear.promise);
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.director.act).toHaveBeenCalledTimes(1));
  expect(f.session.nativePress(f.op, 2)).toBe(false);
  expect(f.session.nativePress(f.op, 2)).toBe(false);
  result.resolve(clearance);
  await Promise.resolve();
  expect(f.voice.synthesize).not.toHaveBeenCalled();
  clear.resolve();
  await Promise.resolve();
  await Promise.resolve();
  await vi.waitFor(() => expect(f.session.nativePress(f.op, 2)).toBe(true));
  expect(f.transcriber.begin).toHaveBeenCalledTimes(2);
});
it("End during synthesis fences late audio and never marks a prompt heard", async () => {
  const f = await fixture();
  await f.brief();
  const synth = deferred<Buffer>();
  f.voice.synthesize.mockReturnValueOnce(synth.promise);
  f.setDirection(clearance);
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.voice.synthesize).toHaveBeenCalledTimes(1));
  await f.session.endNative(f.op);
  synth.resolve(Buffer.alloc(960));
  await Promise.resolve();
  await Promise.resolve();
  expect(f.done).toHaveBeenCalledTimes(1);
  expect(f.audio).toHaveBeenCalledTimes(1);
});
it("digital silence overrides invented recognized words and cannot issue a clearance", async () => {
  const f = await fixture();
  await f.brief();
  f.setText(LESSON.initial);
  f.setDirection(clearance);
  f.capture(true);
  f.release();
  await vi.waitFor(() => expect(f.director.act).toHaveBeenCalledTimes(2));
  expect(f.director.act.mock.calls.at(-1)![0]).toMatchObject({
    finalTranscript: { text: "", unclear: true },
  });
  expect(f.voice.synthesize).not.toHaveBeenCalled();
});
it("unheard clearance remains pending and model grades never reach public transcripts", async () => {
  const f = await fixture();
  await f.brief();
  f.setDirection(clearance);
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.done).toHaveBeenCalledTimes(2));
  expect(JSON.stringify(f.transcript.mock.calls)).not.toContain(
    "private judgment",
  );
  const ctx = f.director.act.mock.calls.at(-1)![0] as any;
  expect(ctx.scene.stage).toBe("initial");
  expect(f.base.nativeResponseRetirements).toHaveLength(1);
});
it("does not publish scene audio while final transcription is pending", async () => {
  const f = await fixture();
  const final = deferred<{ text: string; unclear: boolean }>();
  f.transcriber.commit.mockReturnValueOnce(final.promise);
  f.capture();
  f.partial(LESSON.initial);
  f.release();
  await Promise.resolve();
  expect(f.director.act).not.toHaveBeenCalled();
  expect(f.voice.synthesize).not.toHaveBeenCalled();
  expect(f.base.nativeTexts).toHaveLength(0);
  final.resolve({ text: "Begin the drill", unclear: false });
  await vi.waitFor(() => expect(f.base.nativeTexts).toHaveLength(1));
});
it("rejected role audio cannot clear the pending prompt or enter measured history", async () => {
  const f = await fixture();
  await f.brief();
  f.audio.mockReturnValue(false);
  f.setDirection(clearance);
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.voice.synthesize).toHaveBeenCalledTimes(1));
  await new Promise((resolve) => setTimeout(resolve, 30));
  expect(f.done).toHaveBeenCalledTimes(1);
  expect((f.provider as any).scene.context()).toMatchObject({
    stage: "initial",
    pending: "clearance",
  });
  expect(
    (f.provider as any).scene
      .context()
      .recentConversation.some(
        (e: any) => e.role === "rio" && e.text === LESSON.clearance,
      ),
  ).toBe(false);
});
it("help preserves latest radio attempt identity and canceled assessment never substitutes an older verdict", async () => {
  const f = await fixture();
  await f.brief();
  const pending = deferred<PrivateAssessment>();
  f.assessor.assess.mockReturnValueOnce(pending.promise);
  f.setDirection(clearance);
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.done).toHaveBeenCalledTimes(2));
  expect(
    f.session.nativePlayback(
      f.op,
      f.done.mock.calls.at(-1)![1],
      480,
      "complete",
    ),
  ).toBe(true);
  f.setText("Review my latest attempt");
  f.setDirection({
    action: "instructor",
    speaker: "instructor",
    context: "Review the latest radio attempt",
    dialogue: "",
    slow: false,
  });
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.base.nativeTexts).toHaveLength(2));
  const state = JSON.parse(f.base.context!.state!);
  expect(state.latestAttempt).toMatchObject({
    turn: { utteranceId: 2 },
    status: "unavailable",
  });
  expect(state.latestAttempt.value).toBeUndefined();
  pending.resolve({ summary: "stale verdict", result: "correct" });
  await Promise.resolve();
  await Promise.resolve();
  expect(JSON.stringify(f.director.observe.mock.calls)).not.toContain(
    "stale verdict",
  );
});
it("public text submission before response.created is retired before admitting new capture", async () => {
  const f = await fixture();
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.base.nativeTexts).toHaveLength(1));
  const reconnect = deferred<void>();
  vi.spyOn(f.base, "connect").mockReturnValueOnce(reconnect.promise);
  expect(f.session.nativePress(f.op, 2)).toBe(false);
  await Promise.resolve();
  expect(f.session.nativePress(f.op, 2)).toBe(false);
  reconnect.resolve();
  await vi.waitFor(() => expect(f.session.nativePress(f.op, 2)).toBe(true));
  expect(f.base.nativeOperationBindings).toEqual([f.op, f.op]);
});
it("End invoked by a final pilot transcript observer starts no model job", async () => {
  const f = await fixture();
  f.transcript.mockImplementation((_op, speaker, _text, final) => {
    if (speaker === "pilot" && final) void f.session.endNative(f.op);
  });
  f.capture();
  f.release();
  await Promise.resolve();
  await Promise.resolve();
  expect(f.director.act).not.toHaveBeenCalled();
  expect(f.assessor.assess).not.toHaveBeenCalled();
  expect(f.voice.synthesize).not.toHaveBeenCalled();
});
it.each([
  "throws",
  "stalls",
])("private startup that %s cannot gate public Training readiness", async (kind) => {
  const f = await fixture(
    kind === "throws"
      ? () => {
          throw new Error("private setup failed");
        }
      : () => new Promise<void>(() => {}),
  );
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.base.nativeTexts).toHaveLength(1));
  expect(f.base.getStatus().state).toBe("connected");
});
it("local role interruption reconciles only local history and preserves pending clearance", async () => {
  const f = await fixture();
  await f.brief();
  const reconcile = vi.spyOn(f.base, "reconcileNativeHistory");
  const cancel = vi.spyOn(f.base, "cancelNativeResponse");
  f.setDirection(clearance);
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.done).toHaveBeenCalledTimes(2));
  const output = f.done.mock.calls.at(-1)![1];
  expect(f.session.nativePress(f.op, 3, output, 240)).toBe(false);
  await vi.waitFor(() => expect(f.session.nativePress(f.op, 3)).toBe(true));
  expect(reconcile).not.toHaveBeenCalled();
  expect(cancel).not.toHaveBeenCalled();
  expect((f.provider as any).scene.context()).toMatchObject({
    stage: "initial",
    pending: "clearance",
    playback: { status: "interrupted", playedSamples: 240 },
  });
});
it("selects independent scene orchestration only for OpenAI Training", async () => {
  const { configuredProvider } = await import("./config");
  const { PersistentTrainingProvider } = await import("./training-realtime");
  expect(
    configuredProvider({
      mode: "training",
      source: "native_client",
      provider: "openai",
    }),
  ).toBeInstanceOf(DirectorTrainingProvider);
  expect(
    configuredProvider({
      mode: "training",
      source: "native_client",
      provider: "deterministic",
    }),
  ).toBeInstanceOf(PersistentTrainingProvider);
  expect(
    configuredProvider({
      mode: "general",
      source: "native_client",
      provider: "openai",
    }),
  ).not.toBeInstanceOf(DirectorTrainingProvider);
});
it.each([
  "Director",
  "ASR",
])("unexpected required %s loss ends the operation without a silent continuation", async (service) => {
  const f = await fixture();
  if (service === "Director") f.failDirector();
  else f.failTranscriber();
  expect(f.provider.getStatus().state).toBe("idle");
  expect(f.session.nativePress(f.op, 1)).toBe(false);
  expect(f.director.act).not.toHaveBeenCalled();
  await vi.waitFor(() => expect(f.base.getStatus().state).toBe("idle"));
});
it("authorized prompt has a 60 second deadline even while local PCM and playback progress continue", async () => {
  const f = await fixture();
  await f.brief();
  f.voice.synthesize.mockResolvedValueOnce(Buffer.alloc(2_880_000, 2));
  f.audio.mockImplementation((op, output, start, pcm) => {
    expect(
      f.session.nativePlayback(op, output, start + pcm.length / 2, "playing"),
    ).toBe(true);
    return true;
  });
  vi.useFakeTimers();
  try {
    f.setDirection(clearance);
    f.capture();
    f.release();
    await vi.advanceTimersByTimeAsync(59999);
    expect(f.provider.getStatus().state).toBe("connected");
    expect((f.provider as any).scene.context()).toMatchObject({
      stage: "initial",
      pending: "clearance",
    });
    await vi.advanceTimersByTimeAsync(2);
    expect(f.provider.getStatus().state).toBe("idle");
    expect(f.done).toHaveBeenCalledTimes(1);
    expect((f.provider as any).scene.context()).toMatchObject({
      stage: "initial",
      pending: "clearance",
    });
  } finally {
    vi.useRealTimers();
  }
});
it("fresh review exposes no conversational pending job as an attempted call", async () => {
  const f = await fixture();
  f.setText("Review my latest attempt");
  f.setDirection({
    action: "instructor",
    speaker: "instructor",
    context: "Review latest attempt",
    dialogue: "",
    slow: false,
  });
  f.assessor.assess.mockReturnValueOnce(new Promise(() => {}));
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.base.nativeTexts).toHaveLength(1));
  const state = JSON.parse(f.base.context!.state!);
  expect(state.latestAttempt).toEqual({ status: "none" });
  expect(state.currentAssessment).toBeUndefined();
  expect(state.latestAssessment).toBeUndefined();
  expect(JSON.stringify(f.director.observe.mock.calls)).not.toContain(
    "latestAttempt",
  );
});

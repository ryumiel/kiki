import { afterEach, expect, it, vi } from "vitest";
import { DeterministicProvider } from "./deterministic";
import type { PrivateAssessment } from "./flight-instructor";
import type { NativeTurnIdentity } from "./provider";
import { ConversationSession } from "./session";
import {
  DirectorTrainingProvider,
  normalizeSpeculativeTranscript,
} from "./training-directed";
import { LESSON } from "./training-drill";
import type { SceneDirection, TowerSceneAction } from "./training-scene";

const candidateLog = vi.hoisted(() => vi.fn());
const failureLog = vi.hoisted(() => vi.fn());
vi.mock("../logging", () => ({
  createLogger: () => ({
    debug: candidateLog,
    info: vi.fn(),
    warn: failureLog,
    error: vi.fn(),
    fatal: vi.fn(),
  }),
}));

const sessions: ConversationSession[] = [];
afterEach(async () => {
  for (const session of sessions.splice(0)) await session.close();
  candidateLog.mockReset();
  failureLog.mockReset();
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
async function fixture(
  privateSetup: () => Promise<void> = async () => {},
  warmup?: (
    text: string,
    slow: boolean,
    signal: AbortSignal,
  ) => Promise<Buffer>,
) {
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
    act: vi.fn(
      async (
        _context: unknown,
        _signal: AbortSignal,
        _onDialogue?: (
          text: string,
          slow: boolean,
          action?: TowerSceneAction,
        ) => void,
      ) => direction,
    ),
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
      warmup ??
        (async (
          _text: string,
          _slow: boolean,
          _signal: AbortSignal,
        ): Promise<Buffer> => Buffer.alloc(960, 2)),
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
  // Per-turn assertions exclude the independent, private startup warmup.
  const warmupCalls = voice.synthesize.mock.calls.slice();
  voice.synthesize.mockClear();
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
    warmupCalls,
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
  expect(f.transcript).toHaveBeenCalledWith(
    f.op,
    "rio",
    LESSON.brief,
    true,
    "instructor",
  );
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
  expect(f.transcript).toHaveBeenCalledWith(
    f.op,
    "rio",
    LESSON.clearance,
    true,
    "tower",
  );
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
it("suppresses unsolicited Instructor media and Core tools while the Director owns a tower turn", async () => {
  const f = await fixture();
  await f.brief();
  const direction = deferred<SceneDirection>();
  f.director.act.mockReturnValueOnce(direction.promise);
  f.setText(LESSON.initial);
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.director.act).toHaveBeenCalledTimes(2));
  const publicAudio = f.audio.mock.calls.length;
  const publicTranscripts = f.transcript.mock.calls.length;
  const publicOutputs = f.done.mock.calls.length;
  expect(f.base.emitNativeResponse(f.op, "unsolicited-instructor")).toBe(false);
  expect(
    f.base.emitNativeTranscript(
      f.op,
      "unsolicited-instructor",
      "rio",
      "PRIVATE_ASSESSMENT_AND_UNAUTHORIZED_CLEARANCE",
      true,
    ),
  ).toBe(false);
  expect(
    f.base.emitNativeAudio(
      f.op,
      "unsolicited-instructor",
      "unsolicited-item",
      0,
      0,
      Buffer.alloc(960, 7),
    ),
  ).toBe(false);
  expect(
    await f.base.proposeNative({
      operationId: f.op,
      responseId: "unsolicited-instructor",
      callId: "core-action",
      name: "execute_comm",
      arguments: { intent: "COMMS.ATC_TOWER_REQUEST_TAKEOFF" },
    }),
  ).toBeNull();
  expect(f.audio).toHaveBeenCalledTimes(publicAudio);
  expect(f.transcript).toHaveBeenCalledTimes(publicTranscripts);
  expect(f.done).toHaveBeenCalledTimes(publicOutputs);
  expect(f.dispatch).not.toHaveBeenCalled();
  expect(Reflect.get(f.provider, "scene").context()).toMatchObject({
    stage: "initial",
    pending: null,
  });
  direction.resolve(clearance);
  await vi.waitFor(() => expect(f.done).toHaveBeenCalledTimes(2));
  expect(f.dispatch).not.toHaveBeenCalled();
  expect(f.base.nativeTexts).toHaveLength(1);
});
it("matching reference patterns and a correct private assessment cannot override Director clarification", async () => {
  const f = await fixture();
  await f.brief();
  f.setText(LESSON.initial);
  f.assessor.assess.mockResolvedValue({
    summary: "Private assessment accepts the initial call",
    result: "correct",
  });
  const clarification = "Say again your complete initial call.";
  f.setDirection({
    action: "clarify",
    speaker: "tower",
    context: "",
    dialogue: clarification,
    slow: false,
  });
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.done).toHaveBeenCalledTimes(2));
  const request = f.director.act.mock.calls[1][0] as {
    reference: { checks: { patternMatched: boolean }[] };
  };
  expect(request.reference.checks).toHaveLength(4);
  expect(request.reference.checks.every((check) => check.patternMatched)).toBe(
    true,
  );
  expect(Reflect.get(f.provider, "latestAssessment")).toMatchObject({
    status: "available",
    value: { result: "correct" },
  });
  expect(
    f.session.nativePlayback(f.op, f.done.mock.calls[1][1], 480, "complete"),
  ).toBe(true);
  expect(Reflect.get(f.provider, "scene").context()).toMatchObject({
    stage: "initial",
    pending: null,
    playback: { text: clarification, status: "complete" },
  });
  expect(f.base.nativeTexts).toHaveLength(1);
});
it("reference misses and private disagreement cannot veto Director completion after measured playback", async () => {
  const f = await fixture();
  await f.brief();
  f.setText(LESSON.initial);
  f.setDirection(clearance);
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.done).toHaveBeenCalledTimes(2));
  expect(
    f.session.nativePlayback(f.op, f.done.mock.calls[1][1], 480, "complete"),
  ).toBe(true);
  f.setText(
    "Gunfighter One One, Runway Three One Left, cleared for takeoff, fly zero four zero, Departure three six zero point two.",
  );
  f.assessor.assess.mockResolvedValue({
    summary: "Private assessment requests further practice",
    result: "needs_practice",
  });
  const completion = "Gunfighter One One, readback correct. Drill complete.";
  f.setDirection({
    action: "complete",
    speaker: "tower",
    context: "",
    dialogue: completion,
    slow: false,
  });
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.done).toHaveBeenCalledTimes(3));
  const request = f.director.act.mock.calls[2][0] as {
    scene: { stage: string; pending: string | null };
    reference: { checks: { item: string; patternMatched: boolean }[] };
  };
  expect(request.scene).toMatchObject({ stage: "readback", pending: null });
  expect(request.reference.checks).toContainEqual(
    expect.objectContaining({ item: "Heading", patternMatched: false }),
  );
  expect(Reflect.get(f.provider, "latestAssessment")).toMatchObject({
    status: "available",
    value: { result: "needs_practice" },
  });
  expect(Reflect.get(f.provider, "scene").context()).toMatchObject({
    stage: "readback",
    pending: null,
  });
  expect(
    f.session.nativePlayback(f.op, f.done.mock.calls[2][1], 480, "complete"),
  ).toBe(true);
  expect(Reflect.get(f.provider, "scene").context()).toMatchObject({
    stage: "complete",
    pending: null,
    playback: { text: completion, status: "complete" },
  });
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
  expect(f.voice.synthesize).toHaveBeenCalledTimes(1);
  f.voice.synthesize.mockClear(); // Successor startup primes its own private cache.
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
  f.setText(LESSON.initial);
  f.setText(LESSON.initial);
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
    finalTranscript: { text: LESSON.initial, unclear: false },
    stage: "initial",
  });
  expect(state.latestAttempt.reference).toBeUndefined();
  expect(state.latestAttempt.value).toBeUndefined();
  const privateRecord = Reflect.get(f.provider, "latestAssessment");
  expect(privateRecord.reference).toMatchObject({
    advisory: true,
    checks: expect.any(Array),
  });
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
it("selects live Training and rejects unconfigured deterministic startup", async () => {
  const { configuredProvider } = await import("./config");
  expect(
    configuredProvider({
      mode: "training",
      voiceRoute: "kiki_frontend",
      provider: "openai",
    }),
  ).toBeInstanceOf(DirectorTrainingProvider);
  expect(() =>
    configuredProvider({
      mode: "training",
      voiceRoute: "kiki_frontend",
      provider: "deterministic",
    }),
  ).toThrow("TRAINING_DETERMINISTIC_UNSUPPORTED");
  expect(
    configuredProvider({
      mode: "general",
      voiceRoute: "kiki_frontend",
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
    // Generation completes just before the deadline; without a measured complete
    // acknowledgement the prompt still times out.
    expect(f.done).toHaveBeenCalledTimes(2);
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
it("coalesces recipient and unfinished transmission fragments before speculative generation", async () => {
  const f = await fixture();
  vi.useFakeTimers();
  try {
    f.capture();
    for (const partial of [
      "Navy Fallon Tower",
      "Navy Fallon Tower, Gunfighter One One",
      "Navy Fallon Tower. Hornet one one.",
      "Gunfighter One One, Runway Three One Left.",
      "Navy Fallon Tower, Gunfighter One One, holding short of runway",
    ]) {
      f.partial(partial);
      await vi.advanceTimersByTimeAsync(600);
      expect(f.director.act).not.toHaveBeenCalled();
    }
    f.partial(LESSON.initial);
    await vi.advanceTimersByTimeAsync(251);
    expect(f.director.act).toHaveBeenCalledTimes(1);
    expect(f.transcriber.commit).not.toHaveBeenCalled();
    expect(f.audio).not.toHaveBeenCalled();
  } finally {
    vi.useRealTimers();
  }
});
it.each([
  LESSON.readback,
  "Gunfighter One One, runway Three One Left, cleared for takeoff, heading zero four zero, three six zero point two",
  "Gunfighter One One, runway 31 left, cleared for takeoff, heading 040, 360.2",
  "Navy Fallon Tower, Hornet One One, ready to depart",
])("overlaps complete-looking radio wording without grading it: %s", async (text) => {
  const f = await fixture();
  vi.useFakeTimers();
  try {
    f.capture();
    f.partial(text);
    await vi.advanceTimersByTimeAsync(251);
    expect(f.director.act).toHaveBeenCalledTimes(1);
    expect(f.director.act.mock.calls[0][0]).toMatchObject({
      phase: "speculative",
      provisionalTranscript: { text },
    });
    expect(f.audio).not.toHaveBeenCalled();
    expect(f.transcriber.commit).not.toHaveBeenCalled();
  } finally {
    vi.useRealTimers();
  }
});
it("spends only one pre-release candidate even after a complete-looking correction", async () => {
  const f = await fixture();
  vi.useFakeTimers();
  try {
    f.capture();
    f.partial(LESSON.initial);
    await vi.advanceTimersByTimeAsync(251);
    f.partial(`${LESSON.initial} Correction, callsign Hornet One One.`);
    await vi.advanceTimersByTimeAsync(600);
    expect(f.director.act).toHaveBeenCalledTimes(1);
    expect(f.audio).not.toHaveBeenCalled();
    f.setText(`${LESSON.initial} Correction, callsign Hornet One One.`);
    f.release();
    await vi.advanceTimersByTimeAsync(100);
    expect(f.director.act).toHaveBeenCalledTimes(2);
    expect(f.director.act.mock.calls.at(-1)![0]).toMatchObject({
      phase: "released",
      finalTranscript: { text: expect.stringContaining("Hornet") },
    });
  } finally {
    vi.useRealTimers();
  }
});
it("prefetches a matching speculative dialogue privately and reuses it only after final release", async () => {
  const f = await fixture();
  await f.brief();
  f.director.act.mockImplementationOnce(
    async (_context, _signal, onDialogue) => {
      onDialogue?.(
        LESSON.clearance.slice(0, LESSON.clearance.indexOf("Wind")),
        false,
      );
      return clearance;
    },
  );
  f.setText(LESSON.initial);
  vi.useFakeTimers();
  try {
    f.capture();
    f.partial(LESSON.initial);
    await vi.advanceTimersByTimeAsync(251);
    expect(f.director.act).toHaveBeenCalledTimes(2);
    expect(f.voice.synthesize).toHaveBeenCalled();
    expect(f.audio).toHaveBeenCalledTimes(1);
    expect(f.done).toHaveBeenCalledTimes(1);
    expect((f.provider as any).scene.context()).toMatchObject({
      stage: "initial",
      pending: null,
    });
    expect(f.assessor.assess).toHaveBeenCalledTimes(1);
    f.release();
    await vi.advanceTimersByTimeAsync(200);
    expect(f.director.act).toHaveBeenCalledTimes(2);
    expect(f.done).toHaveBeenCalledTimes(2);
    expect(f.director.act.mock.calls.at(-1)![0]).toMatchObject({
      phase: "speculative",
      provisionalTranscript: { text: LESSON.initial },
    });
  } finally {
    vi.useRealTimers();
  }
});
it("a revised final transcript discards speculative PCM and regenerates authoritative dialogue", async () => {
  const f = await fixture();
  await f.brief();
  f.voice.synthesize.mockResolvedValueOnce(Buffer.alloc(960, 7));
  f.director.act.mockImplementationOnce(
    async (_context, _signal, onDialogue) => {
      onDialogue?.("Gunfighter One One, Navy Fallon Tower. ", false);
      return clearance;
    },
  );
  const corrected = {
    ...clearance,
    action: "clarify" as const,
    dialogue: "Say again your assigned callsign.",
  };
  f.director.act.mockResolvedValueOnce(corrected);
  f.setText(
    "Navy Fallon Tower Hornet One One holding short Runway Three One Left ready to depart",
  );
  vi.useFakeTimers();
  try {
    f.capture();
    f.partial(LESSON.initial);
    await vi.advanceTimersByTimeAsync(251);
    expect(f.audio).toHaveBeenCalledTimes(1);
    f.release();
    await vi.advanceTimersByTimeAsync(100);
    expect(f.director.act).toHaveBeenCalledTimes(3);
    expect(f.director.act.mock.calls.at(-1)![0]).toMatchObject({
      phase: "released",
      finalTranscript: { text: expect.stringContaining("Hornet") },
    });
    expect(
      f.audio.mock.calls
        .slice(1)
        .every((call) => call[3].equals(Buffer.alloc(960, 2))),
    ).toBe(true);
    expect(f.voice.synthesize.mock.calls[0][2].aborted).toBe(true);
  } finally {
    vi.useRealTimers();
  }
});
it("serial speculative work is bounded and never accepts a scene while PTT remains held", async () => {
  const f = await fixture();
  f.director.act.mockResolvedValue(clearance);
  vi.useFakeTimers();
  try {
    f.capture();
    for (const tail of ["one", "two", "three", "four", "five"]) {
      f.partial(`Navy Fallon Tower Gunfighter ${tail}, ready to depart.`);
      await vi.advanceTimersByTimeAsync(251);
    }
    expect(f.director.act).toHaveBeenCalledTimes(1);
    expect(f.transcriber.commit).not.toHaveBeenCalled();
    expect(f.audio).not.toHaveBeenCalled();
    expect((f.provider as any).scene.context()).toMatchObject({
      stage: "initial",
      pending: "brief",
    });
  } finally {
    vi.useRealTimers();
  }
});
it("canceled speculative inference and late streamed prefixes cannot publish or feed a successor capture", async () => {
  const f = await fixture();
  const result = deferred<SceneDirection>();
  let prefix: ((text: string, slow: boolean) => void) | undefined;
  f.director.act.mockImplementationOnce((_context, _signal, onDialogue) => {
    prefix = onDialogue;
    return result.promise;
  });
  vi.useFakeTimers();
  try {
    f.capture();
    f.partial(LESSON.initial);
    await vi.advanceTimersByTimeAsync(251);
    expect(f.session.nativeAbortInput(f.op, 1)).toBe(true);
    await vi.advanceTimersByTimeAsync(0);
    expect(f.session.nativePress(f.op, 2)).toBe(true);
    prefix?.(LESSON.clearance, false);
    result.resolve(clearance);
    await vi.advanceTimersByTimeAsync(0);
    expect(f.voice.synthesize).not.toHaveBeenCalled();
    expect(f.audio).not.toHaveBeenCalled();
    expect((f.provider as any).scene.context()).toMatchObject({
      pending: "brief",
      stage: "initial",
    });
  } finally {
    vi.useRealTimers();
  }
});
it("numeric punctuation is never erased to reuse a speculative candidate", () => {
  expect(
    normalizeSpeculativeTranscript("Gunfighter One One, ready to depart."),
  ).toBe(normalizeSpeculativeTranscript("gunfighter one one ready to depart"));
  for (const [a, b] of [
    ["360.2", "3602"],
    ["-.2", ".2"],
    ["-040", "040"],
    ["+040", "040"],
    [".2", "2"],
    ["3:1", "31"],
  ])
    expect(normalizeSpeculativeTranscript(a)).not.toBe(
      normalizeSpeculativeTranscript(b),
    );
});
it("reserves a second candidate for late ASR deltas during finalization and selects it once", async () => {
  const f = await fixture();
  await f.brief();
  const final = deferred<{ text: string; unclear: boolean }>();
  f.transcriber.commit.mockReturnValueOnce(final.promise);
  f.director.act.mockResolvedValue(clearance);
  vi.useFakeTimers();
  try {
    f.capture();
    f.partial("Navy Fallon Tower, Gunfighter One One, ready to depart.");
    await vi.advanceTimersByTimeAsync(251);
    f.partial("Navy Fallon Tower Gunfighter One One holding short");
    await vi.advanceTimersByTimeAsync(251);
    expect(f.director.act).toHaveBeenCalledTimes(2);
    f.release();
    f.partial(LESSON.initial);
    await vi.advanceTimersByTimeAsync(51);
    expect(f.director.act).toHaveBeenCalledTimes(3);
    expect(f.done).toHaveBeenCalledTimes(1);
    final.resolve({ text: LESSON.initial, unclear: false });
    await vi.advanceTimersByTimeAsync(100);
    expect(f.director.act).toHaveBeenCalledTimes(3);
    expect(f.done).toHaveBeenCalledTimes(2);
    expect(f.director.act.mock.calls.at(-1)![0]).toMatchObject({
      phase: "speculative",
      provisionalTranscript: { text: LESSON.initial },
    });
  } finally {
    vi.useRealTimers();
  }
});
it("changed streamed speed discards prefetch and synthesizes final validated speed", async () => {
  const f = await fixture();
  await f.brief();
  f.director.act.mockImplementationOnce(
    async (_context, _signal, onDialogue) => {
      onDialogue?.("Gunfighter One One, Navy Fallon Tower. ", false);
      await Promise.resolve();
      return { ...clearance, slow: true };
    },
  );
  f.setText(LESSON.initial);
  vi.useFakeTimers();
  try {
    f.capture();
    f.partial(LESSON.initial);
    await vi.advanceTimersByTimeAsync(251);
    f.release();
    await vi.advanceTimersByTimeAsync(100);
    expect(f.voice.synthesize.mock.calls[0][1]).toBe(false);
    expect(f.voice.synthesize.mock.calls.at(-1)![1]).toBe(true);
    expect(f.voice.synthesize.mock.calls[0][2].aborted).toBe(true);
    expect(f.done).toHaveBeenCalledTimes(2);
  } finally {
    vi.useRealTimers();
  }
});
it("End while a later incremental phrase is pending fences all remaining audio", async () => {
  const f = await fixture();
  await f.brief();
  const later = deferred<Buffer>();
  f.voice.synthesize
    .mockResolvedValueOnce(Buffer.alloc(960, 2))
    .mockReturnValueOnce(later.promise);
  f.director.act.mockImplementationOnce(
    async (_context, _signal, onDialogue) => {
      onDialogue?.(LESSON.clearance, false);
      return clearance;
    },
  );
  f.setDirection(clearance);
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.audio).toHaveBeenCalledTimes(2));
  await f.session.endNative(f.op);
  later.resolve(Buffer.alloc(960, 9));
  await new Promise((resolve) => setTimeout(resolve, 30));
  expect(f.audio).toHaveBeenCalledTimes(2);
  expect(f.done).toHaveBeenCalledTimes(1);
});
it("oversize final text cannot hide a late correction by matching a truncated speculative prefix", async () => {
  const f = await fixture();
  await f.brief();
  f.director.act.mockImplementationOnce(
    async (_context, _signal, onDialogue) => {
      onDialogue?.("Gunfighter One One, Navy Fallon Tower. ", false);
      return clearance;
    },
  );
  f.setText(
    LESSON.initial +
      " additional words".repeat(400) +
      " correction Hornet One One",
  );
  vi.useFakeTimers();
  try {
    f.capture();
    f.partial(LESSON.initial);
    await vi.advanceTimersByTimeAsync(251);
    expect(f.voice.synthesize).toHaveBeenCalled();
    expect(f.audio).toHaveBeenCalledTimes(1);
    f.release();
    await vi.advanceTimersByTimeAsync(100);
    expect(f.provider.getStatus().state).toBe("idle");
    expect(f.audio).toHaveBeenCalledTimes(1);
    expect(f.done).toHaveBeenCalledTimes(1);
  } finally {
    vi.useRealTimers();
  }
});
it("oversize partial text is never submitted as a truncated speculative candidate", async () => {
  const f = await fixture();
  vi.useFakeTimers();
  try {
    f.capture();
    f.partial("Navy Fallon Tower " + "long words ".repeat(500));
    await vi.advanceTimersByTimeAsync(500);
    expect(f.director.act).not.toHaveBeenCalled();
    expect(f.voice.synthesize).not.toHaveBeenCalled();
  } finally {
    vi.useRealTimers();
  }
});
it("release never starts a reserved candidate from an old partial; only a new trailing delta can", async () => {
  const f = await fixture();
  const final = deferred<{ text: string; unclear: boolean }>();
  f.transcriber.commit.mockReturnValueOnce(final.promise);
  vi.useFakeTimers();
  try {
    f.capture();
    f.partial("Begin the drill");
    await vi.advanceTimersByTimeAsync(251);
    f.partial("Begin the second current request");
    await vi.advanceTimersByTimeAsync(251);
    expect(f.director.act).toHaveBeenCalledTimes(1);
    f.partial("Begin the third unfinished current request");
    await vi.advanceTimersByTimeAsync(100);
    f.release();
    await vi.advanceTimersByTimeAsync(300);
    expect(f.director.act).toHaveBeenCalledTimes(1);
    const completed = "Begin the third completed current request please.";
    f.partial(completed);
    await vi.advanceTimersByTimeAsync(51);
    expect(f.director.act).toHaveBeenCalledTimes(2);
    expect(f.director.act.mock.calls.at(-1)![0]).toMatchObject({
      phase: "speculative",
      provisionalTranscript: { text: completed },
    });
    final.resolve({ text: completed, unclear: false });
    await vi.advanceTimersByTimeAsync(0);
    expect(f.director.act).toHaveBeenCalledTimes(2);
  } finally {
    vi.useRealTimers();
  }
});
it("a candidate settling after release cannot reschedule an unchanged pre-release partial", async () => {
  const f = await fixture();
  const pending = deferred<SceneDirection>();
  const final = deferred<{ text: string; unclear: boolean }>();
  f.director.act.mockReturnValueOnce(pending.promise);
  f.transcriber.commit.mockReturnValueOnce(final.promise);
  vi.useFakeTimers();
  try {
    f.capture();
    f.partial("Begin the drill");
    await vi.advanceTimersByTimeAsync(251);
    f.partial("Begin the revised current request please");
    f.release();
    pending.resolve({
      action: "brief",
      speaker: "instructor",
      dialogue: "",
      context: "",
      slow: false,
    });
    await vi.advanceTimersByTimeAsync(300);
    expect(f.director.act).toHaveBeenCalledTimes(1);
    expect(f.base.nativeTexts).toHaveLength(0);
  } finally {
    vi.useRealTimers();
  }
});
it("finalizing speculation waits for a complete ending or punctuation on a new trailing partial", async () => {
  const f = await fixture();
  const final = deferred<{ text: string; unclear: boolean }>();
  f.transcriber.commit.mockReturnValueOnce(final.promise);
  vi.useFakeTimers();
  try {
    f.capture();
    f.partial("Begin the drill");
    f.release();
    f.partial("Begin the current request");
    await vi.advanceTimersByTimeAsync(100);
    expect(f.director.act).not.toHaveBeenCalled();
    const completed = "Begin the drill please.";
    f.partial(completed);
    await vi.advanceTimersByTimeAsync(51);
    expect(f.director.act).toHaveBeenCalledTimes(1);
    expect(f.base.nativeTexts).toHaveLength(0);
    final.resolve({ text: completed, unclear: false });
    await vi.advanceTimersByTimeAsync(0);
    expect(f.director.act).toHaveBeenCalledTimes(1);
    expect(f.base.nativeTexts).toEqual([completed]);
  } finally {
    vi.useRealTimers();
  }
});
it.each([
  "Navy Fallon Tower, Gunfighter One One, holding short runway three one left, ready for departure",
  "Gunfighter One One, runway three one left, cleared for takeoff, heading zero four zero, departure three six zero point two",
])("prefetches a new complete unpunctuated trailing partial privately: %s", async (completed) => {
  const f = await fixture();
  await f.brief();
  const final = deferred<{ text: string; unclear: boolean }>();
  f.transcriber.commit.mockReturnValueOnce(final.promise);
  f.director.act.mockImplementationOnce(
    async (_context, _signal, onDialogue) => {
      onDialogue?.("Gunfighter One One,", false, "clearance");
      return clearance;
    },
  );
  vi.useFakeTimers();
  try {
    f.capture();
    f.partial("Navy Fallon Tower Gunfighter One One holding short");
    f.release();
    f.partial(completed);
    await vi.advanceTimersByTimeAsync(49);
    expect(f.director.act).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(f.director.act).toHaveBeenCalledTimes(2);
    expect(f.director.act.mock.calls.at(-1)![0]).toMatchObject({
      phase: "speculative",
      provisionalTranscript: { text: completed },
    });
    expect(f.voice.synthesize).toHaveBeenCalled();
    expect(f.audio).toHaveBeenCalledTimes(1);
    expect(f.done).toHaveBeenCalledTimes(1);
    expect(f.assessor.assess).toHaveBeenCalledTimes(1);
    expect((f.provider as any).scene.context()).toMatchObject({
      stage: "initial",
      pending: null,
    });
    final.resolve({ text: completed, unclear: false });
    await vi.advanceTimersByTimeAsync(200);
    expect(f.director.act).toHaveBeenCalledTimes(2);
    expect(f.done).toHaveBeenCalledTimes(2);
  } finally {
    vi.useRealTimers();
  }
});
it.each([
  [
    "Navy Fallon Tower Gunfighter One One ready for departure",
    "Navy Fallon Tower Gunfighter One One ready for departure correction callsign Hornet One One",
  ],
  [
    "Gunfighter One One runway three one left heading zero four zero departure 360.2",
    "Gunfighter One One runway three one left heading zero four zero departure 360.3",
  ],
  [
    "Gunfighter One One runway three one left heading zero four zero departure 360.2",
    "Gunfighter One One runway three one left heading zero four zero departure 360.2.",
  ],
])("discards private trailing-candidate PCM when the final extends or corrects it: %s", async (candidate, finalText) => {
  const f = await fixture();
  await f.brief();
  const final = deferred<{ text: string; unclear: boolean }>();
  f.transcriber.commit.mockReturnValueOnce(final.promise);
  f.voice.synthesize.mockResolvedValueOnce(Buffer.alloc(960, 7));
  f.director.act.mockImplementationOnce(
    async (_context, _signal, onDialogue) => {
      onDialogue?.("Gunfighter One One,", false, "clearance");
      return clearance;
    },
  );
  f.director.act.mockResolvedValueOnce({
    ...clearance,
    action: "clarify",
    dialogue: "Say again your complete transmission.",
  });
  vi.useFakeTimers();
  try {
    f.capture();
    f.release();
    f.partial(candidate);
    await vi.advanceTimersByTimeAsync(50);
    expect(f.director.act).toHaveBeenCalledTimes(2);
    expect(f.audio).toHaveBeenCalledTimes(1);
    final.resolve({ text: finalText, unclear: false });
    await vi.advanceTimersByTimeAsync(200);
    expect(f.director.act).toHaveBeenCalledTimes(3);
    expect(f.director.act.mock.calls.at(-1)![0]).toMatchObject({
      phase: "released",
      finalTranscript: { text: finalText },
    });
    expect(f.voice.synthesize.mock.calls[0][2].aborted).toBe(true);
    expect(
      f.audio.mock.calls
        .slice(1)
        .every((call) => call[3].equals(Buffer.alloc(960, 2))),
    ).toBe(true);
  } finally {
    vi.useRealTimers();
  }
});
it.each([
  "Navy Fallon Tower Gunfighter One One ready for departure",
  "Gunfighter One One runway three one left heading zero four zero departure 360.2",
])("does not speculate from a complete held snapshot merely because PTT was released: %s", async (text) => {
  const f = await fixture();
  const final = deferred<{ text: string; unclear: boolean }>();
  f.transcriber.commit.mockReturnValueOnce(final.promise);
  vi.useFakeTimers();
  try {
    f.capture();
    f.partial(text);
    await vi.advanceTimersByTimeAsync(100);
    f.release();
    await vi.advanceTimersByTimeAsync(300);
    expect(f.director.act).not.toHaveBeenCalled();
    expect(f.voice.synthesize).not.toHaveBeenCalled();
  } finally {
    vi.useRealTimers();
  }
});
it.each([
  "Navy Fallon Tower Gunfighter One One holding short runway three one left",
  "Gunfighter One One cleared for takeoff heading zero four zero",
  "Gunfighter One One runway three one left departure three six zero point",
])("does not schedule an incomplete unpunctuated trailing clause: %s", async (text) => {
  const f = await fixture();
  const final = deferred<{ text: string; unclear: boolean }>();
  f.transcriber.commit.mockReturnValueOnce(final.promise);
  vi.useFakeTimers();
  try {
    f.capture();
    f.release();
    f.partial(text);
    await vi.advanceTimersByTimeAsync(300);
    expect(f.director.act).not.toHaveBeenCalled();
    expect(f.voice.synthesize).not.toHaveBeenCalled();
  } finally {
    vi.useRealTimers();
  }
});
it("End fences a new trailing candidate and its late final transcript", async () => {
  const f = await fixture();
  const final = deferred<{ text: string; unclear: boolean }>();
  const result = deferred<SceneDirection>();
  let prefix:
    | ((text: string, slow: boolean, action?: TowerSceneAction) => void)
    | undefined;
  f.transcriber.commit.mockReturnValueOnce(final.promise);
  f.director.act.mockImplementationOnce((_context, _signal, onDialogue) => {
    prefix = onDialogue;
    return result.promise;
  });
  vi.useFakeTimers();
  try {
    f.capture();
    f.release();
    const text = "Navy Fallon Tower Gunfighter One One ready for departure";
    f.partial(text);
    await vi.advanceTimersByTimeAsync(50);
    expect(f.director.act).toHaveBeenCalledTimes(1);
    await f.session.endNative(f.op);
    expect(f.director.act.mock.calls[0][1].aborted).toBe(true);
    prefix?.("Gunfighter One One,", false, "clearance");
    result.resolve(clearance);
    final.resolve({ text, unclear: false });
    await vi.advanceTimersByTimeAsync(300);
    expect(f.voice.synthesize).not.toHaveBeenCalled();
    expect(f.audio).not.toHaveBeenCalled();
    expect(f.base.nativeTexts).toHaveLength(0);
    expect(f.assessor.assess).not.toHaveBeenCalled();
  } finally {
    vi.useRealTimers();
  }
});
it("plays the validated first tower phrase while full Director direction is stalled", async () => {
  const f = await fixture();
  await f.brief();
  const full = deferred<SceneDirection>();
  f.director.act.mockImplementationOnce((_context, _signal, onDialogue) => {
    onDialogue?.("Gunfighter One One,", false, "clearance");
    return full.promise;
  });
  f.setText(LESSON.initial);
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.audio).toHaveBeenCalledTimes(2));
  expect(f.done).toHaveBeenCalledTimes(1);
  const operation = Reflect.get(f.session, "nativeOperation");
  expect(operation.generationDone).toBe(false);
  expect(operation.expectedOutput).toBeNull();
  expect((f.provider as any).scene.context()).toMatchObject({
    stage: "initial",
    pending: "clearance",
  });
  await new Promise((resolve) => setTimeout(resolve, 30));
  const rio = f.transcript.mock.calls.filter((call) => call[1] === "rio");
  expect(rio.at(-1)?.[4]).toBe("tower");
  expect(rio.at(-1)![2]).toBe("Gunfighter One One,");
  expect(rio.at(-1)![3]).toBe(false);
  full.resolve(clearance);
  await vi.waitFor(() => expect(f.done).toHaveBeenCalledTimes(2));
  const finalSamples = f.done.mock.calls.at(-1)![2];
  expect(
    f.audio.mock.calls
      .slice(1)
      .reduce((sum, call) => sum + call[3].length / 2, 0),
  ).toBe(finalSamples);
  expect(
    f.session.nativePlayback(
      f.op,
      f.done.mock.calls.at(-1)![1],
      finalSamples,
      "complete",
    ),
  ).toBe(true);
  expect((f.provider as any).scene.context()).toMatchObject({
    stage: "readback",
    pending: null,
  });
});
it.each([
  "prefix",
  "speed",
  "action",
  "terminal",
  "context",
  "malformed",
])("%s inconsistency after early tower audio ends the operation without fallback", async (kind) => {
  const f = await fixture();
  await f.brief();
  const full = deferred<SceneDirection>();
  let update:
    | ((text: string, slow: boolean, action?: TowerSceneAction) => void)
    | undefined;
  f.director.act.mockImplementationOnce((_context, _signal, onDialogue) => {
    update = onDialogue;
    onDialogue?.("Gunfighter One One,", false, "clearance");
    return full.promise;
  });
  f.setText(LESSON.initial);
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.audio).toHaveBeenCalledTimes(2));
  if (kind === "prefix") update?.("Hornet One One,", false, "clearance");
  else if (kind === "speed") update?.("Gunfighter One One,", true, "clearance");
  else if (kind === "action") update?.("Gunfighter One One,", false, "clarify");
  else if (kind === "terminal")
    full.resolve({ ...clearance, dialogue: "Different terminal words." });
  else if (kind === "context")
    full.resolve({ ...clearance, context: "Changed final context" });
  else full.reject(new Error("malformed terminal"));
  await vi.waitFor(() => expect(f.provider.getStatus().state).toBe("idle"));
  full.resolve(clearance);
  await new Promise((resolve) => setTimeout(resolve, 30));
  expect(f.director.act).toHaveBeenCalledTimes(2);
  expect(f.done).toHaveBeenCalledTimes(1);
  expect((f.provider as any).scene.context()).toMatchObject({
    stage: "initial",
    pending: "clearance",
  });
});
it("early clearance interrupted before full direction remains pending and never truncates a provider item", async () => {
  const f = await fixture();
  await f.brief();
  const full = deferred<SceneDirection>();
  const reconcile = vi.spyOn(f.base, "reconcileNativeHistory");
  f.director.act.mockImplementationOnce((_context, _signal, onDialogue) => {
    onDialogue?.("Gunfighter One One,", false, "clearance");
    return full.promise;
  });
  f.setText(LESSON.initial);
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.audio).toHaveBeenCalledTimes(2));
  const output = f.audio.mock.calls.at(-1)![1];
  expect(f.session.nativePress(f.op, 3, output, 240)).toBe(false);
  await vi.waitFor(() => expect(f.session.nativePress(f.op, 3)).toBe(true));
  full.resolve(clearance);
  await Promise.resolve();
  expect(reconcile).not.toHaveBeenCalled();
  expect(f.done).toHaveBeenCalledTimes(1);
  expect((f.provider as any).scene.context()).toMatchObject({
    stage: "initial",
    pending: "clearance",
    playback: { status: "interrupted", playedSamples: 240 },
  });
});
it("early completion advances only after full direction and exact measured playback", async () => {
  const f = await fixture();
  await f.brief();
  f.setDirection(clearance);
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.done).toHaveBeenCalledTimes(2));
  expect(
    f.session.nativePlayback(
      f.op,
      f.done.mock.calls.at(-1)![1],
      f.done.mock.calls.at(-1)![2],
      "complete",
    ),
  ).toBe(true);
  const full = deferred<SceneDirection>();
  f.director.act.mockImplementationOnce((_context, _signal, onDialogue) => {
    onDialogue?.("Readback correct.", false, "complete");
    return full.promise;
  });
  f.setText(LESSON.readback);
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.audio).toHaveBeenCalledTimes(3));
  expect((f.provider as any).scene.context()).toMatchObject({
    stage: "readback",
    pending: null,
  });
  full.resolve({
    action: "complete",
    speaker: "tower",
    context: "",
    dialogue: "Readback correct. Drill complete.",
    slow: false,
  });
  await vi.waitFor(() => expect(f.done).toHaveBeenCalledTimes(3));
  expect((f.provider as any).scene.context()).toMatchObject({
    stage: "readback",
  });
  expect(
    f.session.nativePlayback(
      f.op,
      f.done.mock.calls.at(-1)![1],
      f.done.mock.calls.at(-1)![2],
      "complete",
    ),
  ).toBe(true);
  expect((f.provider as any).scene.context()).toMatchObject({
    stage: "complete",
  });
});
it("early streaming waits for final transcript confirmation even if PCM is already ready", async () => {
  const f = await fixture();
  await f.brief();
  const final = deferred<{ text: string; unclear: boolean }>();
  const full = deferred<SceneDirection>();
  f.transcriber.commit.mockReturnValueOnce(final.promise);
  f.director.act.mockImplementationOnce((_context, _signal, onDialogue) => {
    onDialogue?.("Gunfighter One One,", false, "clearance");
    return full.promise;
  });
  vi.useFakeTimers();
  try {
    f.capture();
    f.partial(LESSON.initial);
    await vi.advanceTimersByTimeAsync(251);
    expect(f.voice.synthesize).toHaveBeenCalled();
    f.release();
    await vi.advanceTimersByTimeAsync(100);
    expect(f.audio).toHaveBeenCalledTimes(1);
    final.resolve({ text: LESSON.initial, unclear: false });
    await vi.advanceTimersByTimeAsync(30);
    expect(f.audio).toHaveBeenCalledTimes(2);
  } finally {
    vi.useRealTimers();
  }
});
it("interrupted early radio speech owns the latest attempt even before its Director terminal", async () => {
  const f = await fixture();
  await f.brief();
  const full = deferred<SceneDirection>();
  const privateResult = deferred<PrivateAssessment>();
  f.assessor.assess.mockReturnValueOnce(privateResult.promise);
  f.director.act.mockImplementationOnce((_context, _signal, onDialogue) => {
    onDialogue?.("Gunfighter One One,", false, "clearance");
    return full.promise;
  });
  f.setText(LESSON.initial);
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.audio).toHaveBeenCalledTimes(2));
  expect(
    f.session.nativePress(f.op, 3, f.audio.mock.calls.at(-1)![1], 240),
  ).toBe(false);
  await vi.waitFor(() => expect(f.session.nativePress(f.op, 3)).toBe(true));
  f.setText("Review my latest attempt");
  f.setDirection({
    action: "instructor",
    speaker: "instructor",
    context: "Review latest attempt",
    dialogue: "",
    slow: false,
  });
  expect(f.session.nativeInput(f.op, 3, 0, Buffer.alloc(960, 1))).toBe(true);
  expect(f.session.nativeRelease(f.op, 3, 480)).toBe(true);
  await vi.waitFor(() => expect(f.base.nativeTexts).toHaveLength(2));
  expect(JSON.parse(f.base.context!.state!).latestAttempt).toMatchObject({
    turn: { utteranceId: 2 },
    status: "unavailable",
  });
  full.resolve(clearance);
  privateResult.resolve({ summary: "late old assessment", result: "correct" });
  await Promise.resolve();
  expect(JSON.parse(f.base.context!.state!).latestAttempt).toMatchObject({
    turn: { utteranceId: 2 },
    status: "unavailable",
  });
});
it.each([
  "audio",
  "transcript",
])("reentrant End from an early %s observer fences all remaining phrases", async (kind) => {
  const f = await fixture();
  await f.brief();
  const full = deferred<SceneDirection>();
  f.director.act.mockImplementationOnce((_context, _signal, onDialogue) => {
    onDialogue?.("Gunfighter One One,", false, "clearance");
    return full.promise;
  });
  if (kind === "audio")
    f.audio.mockImplementationOnce(() => {
      void f.session.endNative(f.op);
      return true;
    });
  else
    f.transcript.mockImplementation((_op, speaker, _text, final) => {
      if (speaker === "rio" && !final) void f.session.endNative(f.op);
    });
  f.setText(LESSON.initial);
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.provider.getStatus().state).toBe("idle"));
  full.resolve(clearance);
  await new Promise((resolve) => setTimeout(resolve, 30));
  expect(f.audio).toHaveBeenCalledTimes(2);
  expect(f.done).toHaveBeenCalledTimes(1);
});
it("first synthesized phrase validation failure cannot admit public audio or reserve a prompt", async () => {
  const f = await fixture();
  await f.brief();
  const full = deferred<SceneDirection>();
  f.voice.synthesize.mockResolvedValueOnce(Buffer.alloc(1));
  f.director.act.mockImplementationOnce((_context, _signal, onDialogue) => {
    onDialogue?.("Gunfighter One One,", false, "clearance");
    return full.promise;
  });
  f.setText(LESSON.initial);
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.provider.getStatus().state).toBe("idle"));
  full.resolve(clearance);
  expect(f.audio).toHaveBeenCalledTimes(1);
  expect(f.done).toHaveBeenCalledTimes(1);
  expect((f.provider as any).scene.context()).toMatchObject({
    stage: "initial",
    pending: null,
  });
});

it("known stale stalled speculation is canceled before final inference and recovery gates generation", async () => {
  const f = await fixture();
  await f.brief();
  const obsolete = deferred<SceneDirection>();
  const recovered = deferred<void>();
  f.director.act.mockReturnValueOnce(obsolete.promise).mockResolvedValueOnce({
    ...clearance,
    action: "clarify",
    dialogue: "Say again your callsign.",
  });
  f.director.connect.mockReturnValueOnce(recovered.promise);
  f.setText("Navy Fallon Tower Hornet One One ready to depart");
  f.capture();
  f.partial(LESSON.initial);
  await vi.waitFor(() => expect(f.director.act).toHaveBeenCalledTimes(2));
  const candidateSignal = f.director.act.mock.calls[1][1];
  f.release();
  await vi.waitFor(() => expect(candidateSignal.aborted).toBe(true));
  expect(f.director.act).toHaveBeenCalledTimes(2);
  recovered.resolve();
  await vi.waitFor(() => expect(f.director.act).toHaveBeenCalledTimes(3));
  expect(f.director.act.mock.calls[2][0]).toMatchObject({
    finalTranscript: { text: expect.stringContaining("Hornet") },
  });
  expect(f.director.act.mock.calls[2][1].aborted).toBe(false);
  await vi.waitFor(() => expect(f.done).toHaveBeenCalledTimes(2));
  obsolete.resolve(clearance);
  await Promise.resolve();
  expect(f.done).toHaveBeenCalledTimes(2);
});
it("End during stale candidate recovery fences authoritative regeneration", async () => {
  const f = await fixture();
  await f.brief();
  const obsolete = deferred<SceneDirection>();
  const recovered = deferred<void>();
  f.director.act.mockReturnValueOnce(obsolete.promise);
  f.director.connect.mockReturnValueOnce(recovered.promise);
  f.setText("A different final call to tower");
  f.capture();
  f.partial(LESSON.initial);
  await vi.waitFor(() => expect(f.director.act).toHaveBeenCalledTimes(2));
  f.release();
  await vi.waitFor(() => expect(f.director.connect).toHaveBeenCalledTimes(2));
  await f.session.endNative(f.op);
  recovered.resolve();
  obsolete.resolve(clearance);
  await Promise.resolve();
  await Promise.resolve();
  expect(f.director.act).toHaveBeenCalledTimes(2);
  expect(f.session.nativeOperationId()).toBeNull();
  expect(f.audio).toHaveBeenCalledTimes(1);
});
it("fallback completion stays readback until measured playback and interruption preserves it", async () => {
  const f = await fixture();
  await f.brief();
  f.setDirection(clearance);
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.done).toHaveBeenCalledTimes(2));
  expect(
    f.session.nativePlayback(
      f.op,
      f.done.mock.calls[1][1],
      f.done.mock.calls[1][2],
      "complete",
    ),
  ).toBe(true);
  f.setDirection({
    action: "complete",
    speaker: "tower",
    context: "",
    slow: false,
    dialogue: "Readback correct. Drill complete.",
  });
  f.setText(LESSON.readback);
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.done).toHaveBeenCalledTimes(3));
  expect((f.provider as any).scene.stage).toBe("readback");
  expect(f.session.nativePress(f.op, 4, f.done.mock.calls[2][1], 240)).toBe(
    false,
  );
  await vi.waitFor(() => expect(f.session.nativePress(f.op, 4)).toBe(true));
  expect((f.provider as any).scene.stage).toBe("readback");
});

it("bounded private context keeps exact attempt for normal reviews and labels omitted evidence", async () => {
  const f = await fixture();
  const record = {
    turn: { operationId: f.op, utteranceId: 2, authorityEpoch: 2 },
    status: "available",
    finalTranscript: {
      text: "Learner exact words ".repeat(200),
      unclear: false,
    },
    stage: "initial",
    reference: { advisory: true, checks: [] },
    value: { summary: "summary", result: "needs_practice" },
  };
  Reflect.set(f.provider, "latestAssessment", record);
  const projection = Reflect.get(f.provider, "contextProjection").bind(
    f.provider,
  );
  const context = {
    scene: {
      stage: "readback",
      pending: null,
      recentConversation: [
        { text: "x".repeat(400) },
        { text: "y".repeat(400) },
      ],
      playback: { status: "complete", text: "z".repeat(1600) },
    },
    latestAttempt: record,
    current: {
      text: "Could you explain my last attempt? ".repeat(100),
      unclear: false,
    },
  };
  const bounded = projection(context);
  const encoded = JSON.stringify({
    channel: null,
    state: JSON.stringify(bounded),
  });
  expect(encoded.length).toBeLessThanOrEqual(8192);
  expect(bounded.latestAttempt.finalTranscript).toEqual(record.finalTranscript);
  expect(bounded.current.textSource).toBe("following_current_user_message");
  expect(record.finalTranscript.text).toHaveLength(4000);
  const pathological = {
    ...context,
    latestAttempt: {
      ...record,
      finalTranscript: { text: "\\".repeat(4096), unclear: false },
    },
  };
  const omitted = projection(pathological);
  expect(
    JSON.stringify({ channel: null, state: JSON.stringify(omitted) }).length,
  ).toBeLessThanOrEqual(8192);
  expect(omitted.latestAttempt).toMatchObject({
    status: "unavailable",
    evidenceOmitted: "context_capacity",
  });
  expect(pathological.latestAttempt.finalTranscript.text).toHaveLength(4096);
});
it("Director advisory observes exact supplied provisional and final words independently", async () => {
  const f = await fixture();
  await f.brief();
  f.setDirection({
    ...clearance,
    action: "clarify",
    dialogue: "Say again your callsign.",
  });
  f.capture();
  f.partial(LESSON.initial);
  await vi.waitFor(() => expect(f.director.act).toHaveBeenCalledTimes(2));
  const provisional = f.director.act.mock.calls[1][0] as any;
  expect(provisional.reference).toMatchObject({ advisory: true });
  expect(
    provisional.reference.checks.find((c: any) => c.item === "Callsign")
      .patternMatched,
  ).toBe(true);
  f.setText("Navy Fallon Tower Hornet One One ready for departure");
  f.release();
  await vi.waitFor(() => expect(f.director.act).toHaveBeenCalledTimes(3));
  const final = f.director.act.mock.calls[2][0] as any;
  expect(
    final.reference.checks.find((c: any) => c.item === "Callsign")
      .patternMatched,
  ).toBe(false);
  expect(final.finalTranscript.text).toContain("Hornet");
  expect(final.reference).not.toHaveProperty("result");
});

function candidateEvents() {
  return candidateLog.mock.calls
    .filter((call) => call[1] === "Training candidate timing")
    .map((call) => call[0]);
}
it("explains held candidate eligibility, stability, and final reuse without transcript telemetry", async () => {
  const f = await fixture();
  vi.useFakeTimers();
  try {
    f.capture();
    f.partial("Begin");
    f.partial("Begin the drill");
    await vi.advanceTimersByTimeAsync(251);
    expect(f.audio).not.toHaveBeenCalled();
    f.release();
    await vi.advanceTimersByTimeAsync(100);
    expect(f.director.act).toHaveBeenCalledTimes(1);
    expect(candidateEvents()).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          event: "rejected",
          reason: "held_partial_incomplete",
          whilePttHeld: true,
        }),
        expect.objectContaining({
          event: "scheduled",
          reason: "eligible",
          requiredStableMs: 250,
        }),
        expect.objectContaining({
          event: "dispatch",
          reason: "stable_candidate",
          whilePttHeld: true,
        }),
        expect.objectContaining({
          event: "reuse",
          reason: "normalized_final_match",
          whilePttHeld: false,
        }),
        expect.objectContaining({
          event: "final_comparison",
          releasedPartialNormalizedMatch: true,
          latestHeldPartialNormalizedMatch: true,
          latestCompleteHeldPartialNormalizedMatch: true,
          candidateNormalizedMatch: true,
        }),
      ]),
    );
    expect(JSON.stringify(candidateEvents())).not.toContain("Begin the drill");
    for (const event of candidateEvents()) {
      expect(event).toMatchObject({
        operationId: f.op,
        utteranceId: 1,
        authorityEpoch: expect.any(Number),
        stableAgeMs: expect.any(Number),
        partialCharacters: expect.any(Number),
      });
      expect(
        Object.keys(event).some((key) =>
          /text|hash|grade|reference|dialogue/i.test(key),
        ),
      ).toBe(false);
    }
  } finally {
    vi.useRealTimers();
  }
});
it("records a useful held candidate cancelled by release before its debounce", async () => {
  const f = await fixture();
  vi.useFakeTimers();
  try {
    f.capture();
    f.partial("Begin the drill");
    await vi.advanceTimersByTimeAsync(100);
    f.release();
    await vi.advanceTimersByTimeAsync(100);
    expect(f.director.act).toHaveBeenCalledTimes(1);
    expect(candidateEvents()).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          event: "released",
          reason: "debounce_cancelled",
        }),
        expect.objectContaining({
          event: "final_comparison",
          latestCompleteHeldPartialNormalizedMatch: true,
          latestCompleteHeldPartialBeforeReleaseMs: 100,
          candidateNormalizedMatch: null,
        }),
        expect.objectContaining({
          event: "authoritative",
          reason: "no_reusable_candidate",
        }),
      ]),
    );
  } finally {
    vi.useRealTimers();
  }
});
it("records mismatching candidates without weakening speculative final admission", async () => {
  const f = await fixture();
  vi.useFakeTimers();
  try {
    f.capture();
    f.partial("Begin the drill");
    await vi.advanceTimersByTimeAsync(251);
    f.setText("Begin the corrected drill");
    f.release();
    await vi.advanceTimersByTimeAsync(100);
    expect(f.director.act).toHaveBeenCalledTimes(2);
    expect(candidateEvents()).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ event: "discard", reason: "final_mismatch" }),
        expect.objectContaining({
          event: "final_comparison",
          candidateNormalizedMatch: false,
          latestCompleteHeldPartialNormalizedMatch: false,
        }),
      ]),
    );
    expect(f.audio).not.toHaveBeenCalled();
  } finally {
    vi.useRealTimers();
  }
});
it("keeps scheduling and publication intact when candidate logging throws", async () => {
  const f = await fixture();
  candidateLog.mockImplementation(() => {
    throw new Error("logging failed");
  });
  vi.useFakeTimers();
  try {
    f.capture();
    f.partial("Begin the drill");
    await vi.advanceTimersByTimeAsync(251);
    f.release();
    await vi.advanceTimersByTimeAsync(100);
    expect(f.director.act).toHaveBeenCalledTimes(1);
    expect(f.base.nativeTexts).toEqual(["Begin the drill"]);
  } finally {
    candidateLog.mockReset();
    vi.useRealTimers();
  }
});

it("privately warms exactly the canonical first clearance phrase without delaying readiness", async () => {
  const synthesis = deferred<Buffer>();
  const warmup = vi.fn(() => synthesis.promise);
  const f = await fixture(undefined, warmup);
  expect(f.warmupCalls).toEqual([
    [
      LESSON.clearance.slice(0, LESSON.clearance.indexOf(",") + 1),
      false,
      expect.any(AbortSignal),
    ],
  ]);
  expect(f.provider.getStatus().state).not.toBe("idle");
  expect(f.audio).not.toHaveBeenCalled();
  expect(f.done).not.toHaveBeenCalled();
  expect(f.transcript).not.toHaveBeenCalled();
  expect(f.director.act).not.toHaveBeenCalled();
  expect(f.base.nativeTexts).toHaveLength(0);
  synthesis.resolve(Buffer.alloc(960, 8));
  await Promise.resolve();
  expect(f.audio).not.toHaveBeenCalled();
  expect(f.transcript).not.toHaveBeenCalled();
});

it("ignores startup role synthesis rejection and preserves readiness", async () => {
  const f = await fixture(undefined, async () => {
    throw new Error("ROLE_VOICE_UNAVAILABLE");
  });
  expect(f.warmupCalls).toHaveLength(1);
  expect(f.provider.getStatus().state).not.toBe("idle");
  expect(f.audio).not.toHaveBeenCalled();
  expect(f.transcript).not.toHaveBeenCalled();
});

it("aborts private startup synthesis when the operation ends", async () => {
  const synthesis = deferred<Buffer>();
  const f = await fixture(undefined, () => synthesis.promise);
  const signal = f.warmupCalls[0][2];
  expect(signal.aborted).toBe(false);
  await f.session.close();
  expect(signal.aborted).toBe(true);
  synthesis.resolve(Buffer.alloc(960, 9));
  await Promise.resolve();
  expect(f.audio).not.toHaveBeenCalled();
  expect(f.transcript).not.toHaveBeenCalled();
  expect(f.director.act).not.toHaveBeenCalled();
});

it("reconnect retires old warmup without letting its completion affect the successor", async () => {
  const synthesis = deferred<Buffer>();
  const f = await fixture(undefined, () => synthesis.promise);
  const oldSignal = f.warmupCalls[0][2];
  const nextSynthesis = deferred<Buffer>();
  f.voice.synthesize.mockReturnValueOnce(nextSynthesis.promise);
  await f.provider.connect();
  expect(oldSignal.aborted).toBe(true);
  expect(f.voice.synthesize).toHaveBeenCalledTimes(1);
  expect(f.voice.synthesize.mock.calls[0][2].aborted).toBe(false);
  synthesis.reject(new Error("ROLE_VOICE_CANCELLED"));
  await Promise.resolve();
  expect(f.provider.getStatus().state).not.toBe("idle");
  expect(f.audio).not.toHaveBeenCalled();
  expect(f.transcript).not.toHaveBeenCalled();
  nextSynthesis.resolve(Buffer.alloc(960));
});

it("does not start warmup after startup has already been aborted", async () => {
  const f = await fixture();
  const connecting = f.provider.connect();
  const disconnecting = f.provider.disconnect();
  await expect(connecting).rejects.toThrow("TRAINING_START_CANCELLED");
  await disconnecting;
  expect(f.voice.synthesize).not.toHaveBeenCalled();
});

it("bounds private startup synthesis with a two second cancellation signal", async () => {
  vi.useFakeTimers();
  // Node's native timeout uses an internal clock; bridge it to the fake clock.
  const timeout = vi.spyOn(AbortSignal, "timeout").mockImplementation((ms) => {
    const controller = new AbortController();
    setTimeout(() => {
      controller.abort(new DOMException("Deadline exceeded", "TimeoutError"));
    }, ms);
    return controller.signal;
  });
  try {
    const synthesis = deferred<Buffer>();
    const f = await fixture(undefined, () => synthesis.promise);
    const signal = f.warmupCalls[0][2];
    expect(timeout).toHaveBeenCalledWith(2000);
    expect(signal.aborted).toBe(false);
    await vi.advanceTimersByTimeAsync(1999);
    expect(signal.aborted).toBe(false);
    await vi.advanceTimersByTimeAsync(1);
    expect(signal.aborted).toBe(true);
    expect(f.provider.getStatus().state).not.toBe("idle");
    expect(f.audio).not.toHaveBeenCalled();
    expect(f.transcript).not.toHaveBeenCalled();
    synthesis.reject(new Error("ROLE_VOICE_CANCELLED"));
    await Promise.resolve();
  } finally {
    timeout.mockRestore();
    vi.useRealTimers();
  }
});

it("keeps generic Instructor observations public while preserving private assessor context", async () => {
  const f = await fixture();
  expect(JSON.parse(f.base.context!.state!)).not.toHaveProperty(
    "latestAttempt",
  );
  const observe = vi.spyOn(f.base, "updateContext");
  const record = {
    status: "available",
    value: { summary: "PRIVATE_ASSESSOR_FACT", result: "needs_practice" },
  };
  const context = {
    phase: "playback",
    latestAttempt: record,
    scene: { stage: "initial" },
  };
  Reflect.get(f.provider, "share").call(f.provider, context);
  const shared = JSON.parse(observe.mock.calls.at(-1)![0].state!);
  expect(shared).toEqual({ phase: "playback", scene: { stage: "initial" } });
  expect(f.assessor.observe.mock.calls.at(-1)![0]).toEqual(context);
  expect(f.director.observe.mock.calls.at(-1)![0]).toEqual(shared);
  expect(context.latestAttempt).toBe(record);
});

it("review retains latest evidence but a later briefing sends only lesson and measured delivery context", async () => {
  const f = await fixture();
  const observe = vi.spyOn(f.base, "updateContext");
  await f.brief();
  f.setText("Navy Fallon Tower, wrong callsign, ready for departure");
  f.setDirection({
    action: "clarify",
    speaker: "tower",
    dialogue: "Say again the complete initial call.",
    context: "",
    slow: false,
  });
  f.assessor.assess.mockResolvedValue({
    summary: "PRIVATE_REVIEW_FACT",
    result: "needs_practice",
  });
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.done).toHaveBeenCalledTimes(2));
  expect(
    f.session.nativePlayback(
      f.op,
      f.done.mock.calls[1][1],
      f.done.mock.calls[1][2],
      "complete",
    ),
  ).toBe(true);
  f.setText("Review my latest attempt");
  f.setDirection({
    action: "instructor",
    speaker: "instructor",
    dialogue: "",
    context: "Review the latest attempt",
    slow: false,
  });
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.base.nativeTexts).toHaveLength(2));
  expect(JSON.parse(f.base.context!.state!).latestAttempt).toMatchObject({
    status: "available",
    value: { summary: "PRIVATE_REVIEW_FACT", result: "needs_practice" },
    turn: { utteranceId: 2 },
  });
  const privateRecord = Reflect.get(f.provider, "latestAssessment");
  const publicAttempt = JSON.parse(f.base.context!.state!).latestAttempt;
  expect(publicAttempt.reference).toBeUndefined();
  expect(JSON.stringify(publicAttempt)).not.toContain("patternMatched");
  expect(privateRecord.reference).toMatchObject({
    advisory: true,
    checks: expect.any(Array),
  });
  expect(privateRecord.value).toEqual(publicAttempt.value);
  expect(privateRecord.turn).toEqual(publicAttempt.turn);
  f.say("OLD_REVIEW_SPEECH");
  f.setText("Please repeat the lesson briefing");
  const direction: SceneDirection = {
    action: "brief",
    speaker: "instructor",
    dialogue: "",
    context: "OLD_REVIEW_AGENDA",
    slow: false,
  };
  f.setDirection(direction);
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.base.nativeTexts).toHaveLength(3));
  const briefing = JSON.parse(f.base.context!.state!);
  expect(briefing).toEqual({
    turn: expect.objectContaining({ utteranceId: 4 }),
    scene: {
      stage: "initial",
      pending: "brief",
      playback: { status: "complete" },
    },
    direction: { ...direction, context: "" },
    current: { text: "Please repeat the lesson briefing", unclear: false },
  });
  expect(JSON.stringify(briefing)).not.toContain("PRIVATE_REVIEW_FACT");
  expect(JSON.stringify(briefing)).not.toContain("OLD_REVIEW_SPEECH");
  expect(direction.context).toBe("OLD_REVIEW_AGENDA");
  for (const [context] of observe.mock.calls) {
    const state = JSON.parse(context.state!);
    if (state.direction?.action !== "instructor")
      expect(state).not.toHaveProperty("latestAttempt");
  }
  expect(JSON.stringify(f.assessor.observe.mock.calls)).toContain(
    "PRIVATE_REVIEW_FACT",
  );
});

it("briefing preserves measured interruption without forwarding interrupted speech", async () => {
  const f = await fixture();
  Reflect.get(f.provider, "scene").interrupted(
    "PRIVATE_INTERRUPTED_SPEECH",
    240,
  );
  f.setText("Repeat the briefing");
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.base.nativeTexts).toHaveLength(1));
  const state = JSON.parse(f.base.context!.state!);
  expect(state.scene.playback).toEqual({
    status: "interrupted",
    playedSamples: 240,
  });
  expect(JSON.stringify(state)).not.toContain("PRIVATE_INTERRUPTED_SPEECH");
  expect(state.current.text).toBe("Repeat the briefing");
});

it("public review retains a correct semantic judgment without exposing private lexical misses", async () => {
  const f = await fixture();
  const record = {
    turn: { operationId: f.op, utteranceId: 17, authorityEpoch: 1 },
    status: "available",
    stage: "initial",
    finalTranscript: {
      text: "Navy Fallon Tower, Gunfighter One One, holding short runway Three One Left, ready to depart",
      unclear: false,
    },
    reference: {
      advisory: true,
      checks: [{ field: "Readiness", patternMatched: false }],
    },
    value: {
      summary: "Complete initial call using an accepted semantic equivalent",
      result: "correct",
    },
  };
  const before = structuredClone(record);
  Reflect.set(f.provider, "latestAssessment", record);
  f.setText("Review my latest attempt");
  f.setDirection({
    action: "instructor",
    speaker: "instructor",
    dialogue: "",
    context: "Review latest attempt",
    slow: false,
  });
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.base.nativeTexts).toHaveLength(1));
  const attempt = JSON.parse(f.base.context!.state!).latestAttempt;
  const { reference, ...expected } = before;
  expect(attempt).toEqual(expected);
  expect(attempt).not.toHaveProperty("reference");
  expect(record).toEqual(before);
  expect(record.reference).toEqual(reference);
  expect(JSON.stringify(f.director.observe.mock.calls)).not.toContain(
    "patternMatched",
  );
});

it("a repeated briefing preserves readback stage and supplies its authoritative next task", async () => {
  const f = await fixture();
  await f.brief();
  f.setText(LESSON.initial);
  f.setDirection(clearance);
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.done).toHaveBeenCalledTimes(2));
  expect(
    f.session.nativePlayback(
      f.op,
      f.done.mock.calls[1][1],
      f.done.mock.calls[1][2],
      "complete",
    ),
  ).toBe(true);
  expect(Reflect.get(f.provider, "scene").stage).toBe("readback");
  f.setText("Repeat the briefing");
  f.setDirection({
    action: "brief",
    speaker: "instructor",
    dialogue: "",
    context: "Repeat the lesson",
    slow: false,
  });
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.base.nativeTexts).toHaveLength(2));
  expect(JSON.parse(f.base.context!.state!).scene).toMatchObject({
    stage: "readback",
    pending: "brief",
  });
  const instructions = f.base.configuration!.instructions;
  expect(instructions).toContain(
    "initial requests the complete initial call; readback requests the complete clearance readback",
  );
  expect(instructions).toContain(
    "in readback, replace the lesson card's initial-call task with the full readback task",
  );
  f.say("This is training only. Give the complete clearance readback.");
  expect(Reflect.get(f.provider, "scene").context()).toMatchObject({
    stage: "readback",
    pending: null,
  });
  f.setText(LESSON.readback);
  f.setDirection({
    action: "complete",
    speaker: "tower",
    dialogue: "Readback correct. Drill complete.",
    context: "",
    slow: false,
  });
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.done).toHaveBeenCalledTimes(4));
  expect(
    f.session.nativePlayback(
      f.op,
      f.done.mock.calls[3][1],
      f.done.mock.calls[3][2],
      "complete",
    ),
  ).toBe(true);
  expect(Reflect.get(f.provider, "scene").stage).toBe("complete");
});

const staleHeldReadback =
  "Gunfighter One One runway three one left cleared for takeoff heading zero four zero departure 360.3";
const correctedHeldReadback = `${staleHeldReadback} correction departure 360.2`;
const completeReadbackDirection: SceneDirection = {
  action: "complete",
  speaker: "tower",
  slow: false,
  context: "",
  dialogue: "Readback correct. Drill complete.",
};
const staleReadbackDirection: SceneDirection = {
  action: "clarify",
  speaker: "tower",
  slow: false,
  context: "",
  dialogue: "Say again your complete readback.",
};
async function heldReplacementFixture() {
  const f = await fixture();
  await f.brief();
  f.setText(LESSON.initial);
  f.setDirection(clearance);
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.done).toHaveBeenCalledTimes(2));
  expect(
    f.session.nativePlayback(
      f.op,
      f.done.mock.calls[1][1],
      f.done.mock.calls[1][2],
      "complete",
    ),
  ).toBe(true);
  f.director.act.mockClear();
  f.voice.synthesize.mockClear();
  f.audio.mockClear();
  f.done.mockClear();
  return f;
}

it.each([
  "settled",
  "in-flight",
])("replaces a stale %s held candidate from corrected current words at release", async (state) => {
  const f = await heldReplacementFixture();
  const final = deferred<{ text: string; unclear: boolean }>();
  const old = deferred<SceneDirection>();
  f.transcriber.commit.mockReturnValueOnce(final.promise);
  f.director.act.mockImplementationOnce((_context, _signal, onDialogue) => {
    onDialogue?.("Gunfighter One One,", false, "clarify");
    return old.promise;
  });
  f.director.act.mockResolvedValueOnce(completeReadbackDirection);
  vi.useFakeTimers();
  try {
    f.capture();
    f.partial(staleHeldReadback);
    await vi.advanceTimersByTimeAsync(250);
    expect(f.director.act).toHaveBeenCalledTimes(1);
    if (state === "settled") old.resolve(staleReadbackDirection);
    await vi.advanceTimersByTimeAsync(1);
    f.partial(correctedHeldReadback);
    await vi.advanceTimersByTimeAsync(62);
    expect(f.director.act).toHaveBeenCalledTimes(1); // Held budget stays one.
    f.release();
    expect(f.transcriber.commit).toHaveBeenCalledTimes(3);
    await vi.advanceTimersByTimeAsync(1);
    if (state === "in-flight") {
      expect(f.director.act).toHaveBeenCalledTimes(1);
      expect(f.director.act.mock.calls[0][1].aborted).toBe(false);
      old.resolve(staleReadbackDirection);
      await vi.advanceTimersByTimeAsync(1);
    }
    expect(f.director.act).toHaveBeenCalledTimes(2);
    expect(f.director.act.mock.calls[1][0]).toMatchObject({
      phase: "speculative",
      provisionalTranscript: { text: correctedHeldReadback },
    });
    expect(f.audio).not.toHaveBeenCalled();
    expect(f.voice.synthesize.mock.calls[0][2].aborted).toBe(true);
    final.resolve({ text: correctedHeldReadback, unclear: false });
    await vi.advanceTimersByTimeAsync(500);
    expect(f.director.act).toHaveBeenCalledTimes(2);
    expect(f.done).toHaveBeenCalledTimes(1);
  } finally {
    vi.useRealTimers();
  }
});

it("release replacement retains the remaining fifty millisecond stability interval", async () => {
  const f = await heldReplacementFixture();
  const final = deferred<{ text: string; unclear: boolean }>();
  f.transcriber.commit.mockReturnValueOnce(final.promise);
  f.director.act
    .mockResolvedValueOnce(staleReadbackDirection)
    .mockResolvedValueOnce(completeReadbackDirection);
  vi.useFakeTimers();
  try {
    f.capture();
    f.partial(staleHeldReadback);
    await vi.advanceTimersByTimeAsync(250);
    f.partial(correctedHeldReadback);
    await vi.advanceTimersByTimeAsync(10);
    f.release();
    await vi.advanceTimersByTimeAsync(39);
    expect(f.director.act).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(f.director.act).toHaveBeenCalledTimes(2);
    expect(f.audio).not.toHaveBeenCalled();
  } finally {
    vi.useRealTimers();
  }
});

it.each([
  "same-normalized",
  "latest-incomplete",
])("does not replace from %s held words at release", async (kind) => {
  const f = await heldReplacementFixture();
  f.transcriber.commit.mockReturnValueOnce(new Promise(() => {}));
  f.director.act.mockResolvedValueOnce(staleReadbackDirection);
  vi.useFakeTimers();
  try {
    f.capture();
    f.partial(staleHeldReadback);
    await vi.advanceTimersByTimeAsync(250);
    f.partial(correctedHeldReadback); // Earlier complete snapshot must not be reused.
    f.partial(
      kind === "same-normalized"
        ? staleHeldReadback.toUpperCase()
        : `${correctedHeldReadback} heading zero`,
    );
    await vi.advanceTimersByTimeAsync(62);
    f.release();
    await vi.advanceTimersByTimeAsync(100);
    expect(f.director.act).toHaveBeenCalledTimes(1);
    expect(f.audio).not.toHaveBeenCalled();
  } finally {
    vi.useRealTimers();
  }
});

it("a newer post-release partial supersedes the pending release replacement timer", async () => {
  const f = await heldReplacementFixture();
  f.transcriber.commit.mockReturnValueOnce(new Promise(() => {}));
  f.director.act
    .mockResolvedValueOnce(staleReadbackDirection)
    .mockResolvedValueOnce(completeReadbackDirection);
  const latest = `${correctedHeldReadback} correction heading zero four zero departure 360.2`;
  vi.useFakeTimers();
  try {
    f.capture();
    f.partial(staleHeldReadback);
    await vi.advanceTimersByTimeAsync(250);
    f.partial(correctedHeldReadback);
    f.release();
    await vi.advanceTimersByTimeAsync(25);
    f.partial(latest);
    await vi.advanceTimersByTimeAsync(49);
    expect(f.director.act).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(f.director.act).toHaveBeenCalledTimes(2);
    expect(f.director.act.mock.calls[1][0]).toMatchObject({
      provisionalTranscript: { text: latest },
    });
  } finally {
    vi.useRealTimers();
  }
});

it("caps replacement speculation at two and discards replacement PCM when the actual final changes", async () => {
  const f = await heldReplacementFixture();
  const final = deferred<{ text: string; unclear: boolean }>();
  f.transcriber.commit.mockReturnValueOnce(final.promise);
  f.director.act
    .mockResolvedValueOnce(staleReadbackDirection)
    .mockImplementationOnce(async (_context, _signal, onDialogue) => {
      onDialogue?.("Readback correct.", false, "complete");
      return completeReadbackDirection;
    })
    .mockResolvedValueOnce(staleReadbackDirection);
  const actual = `${correctedHeldReadback} correction departure 360.4`;
  vi.useFakeTimers();
  try {
    f.capture();
    f.partial(staleHeldReadback);
    await vi.advanceTimersByTimeAsync(250);
    f.partial(correctedHeldReadback);
    await vi.advanceTimersByTimeAsync(62);
    f.release();
    await vi.advanceTimersByTimeAsync(1);
    expect(f.director.act).toHaveBeenCalledTimes(2);
    const replacementSignal = f.voice.synthesize.mock.calls[0][2];
    expect(replacementSignal.aborted).toBe(false);
    f.partial(actual);
    await vi.advanceTimersByTimeAsync(100);
    expect(f.director.act).toHaveBeenCalledTimes(2);
    expect(f.audio).not.toHaveBeenCalled();
    final.resolve({ text: actual, unclear: false });
    await vi.advanceTimersByTimeAsync(500);
    expect(f.director.act).toHaveBeenCalledTimes(3);
    expect(f.director.act.mock.calls[2][0]).toMatchObject({
      phase: "released",
      finalTranscript: { text: actual },
    });
    expect(replacementSignal.aborted).toBe(true);
  } finally {
    vi.useRealTimers();
  }
});

it.each([
  "timer",
  "old-job-settlement",
])("final confirmation wins the release replacement %s race", async (race) => {
  const f = await heldReplacementFixture();
  const final = deferred<{ text: string; unclear: boolean }>();
  const old = deferred<SceneDirection>();
  f.transcriber.commit.mockReturnValueOnce(final.promise);
  f.director.act
    .mockReturnValueOnce(old.promise)
    .mockResolvedValueOnce(completeReadbackDirection);
  vi.useFakeTimers();
  try {
    f.capture();
    f.partial(staleHeldReadback);
    await vi.advanceTimersByTimeAsync(250);
    if (race === "timer") old.resolve(staleReadbackDirection);
    await vi.advanceTimersByTimeAsync(1);
    f.partial(correctedHeldReadback);
    f.release();
    final.resolve({ text: correctedHeldReadback, unclear: false });
    await vi.advanceTimersByTimeAsync(100);
    expect(f.director.act).toHaveBeenCalledTimes(2);
    expect(f.director.act.mock.calls[1][0]).toMatchObject({
      phase: "released",
      finalTranscript: { text: correctedHeldReadback },
    });
    old.resolve(staleReadbackDirection);
    await vi.advanceTimersByTimeAsync(500);
    expect(f.director.act).toHaveBeenCalledTimes(2);
  } finally {
    vi.useRealTimers();
  }
});

it.each([
  "timer",
  "old-job-settlement",
])("End and successor operation fence the pending release replacement %s", async (race) => {
  const f = await heldReplacementFixture();
  const final = deferred<{ text: string; unclear: boolean }>();
  const old = deferred<SceneDirection>();
  let latePrefix:
    | ((text: string, slow: boolean, action?: TowerSceneAction) => void)
    | undefined;
  f.transcriber.commit.mockReturnValueOnce(final.promise);
  f.director.act.mockImplementationOnce((_context, _signal, onDialogue) => {
    latePrefix = onDialogue;
    return old.promise;
  });
  vi.useFakeTimers();
  try {
    f.capture();
    f.partial(staleHeldReadback);
    await vi.advanceTimersByTimeAsync(250);
    if (race === "timer") old.resolve(staleReadbackDirection);
    await vi.advanceTimersByTimeAsync(1);
    f.partial(correctedHeldReadback);
    f.release();
    await f.session.endNative(f.op);
    const successor = await f.session.startNative(f.provider, true);
    expect(successor).toBeTruthy();
    const synthesisCount = f.voice.synthesize.mock.calls.length;
    latePrefix?.("Readback correct.", false, "complete");
    old.resolve(completeReadbackDirection);
    final.resolve({ text: correctedHeldReadback, unclear: false });
    await vi.advanceTimersByTimeAsync(500);
    expect(f.director.act).toHaveBeenCalledTimes(1);
    expect(f.voice.synthesize).toHaveBeenCalledTimes(synthesisCount);
    expect(f.audio).not.toHaveBeenCalled();
    expect(f.done).not.toHaveBeenCalled();
    expect(f.session.nativeOperationId()).toBe(successor);
  } finally {
    vi.useRealTimers();
  }
});

it("End during active release replacement fences its late prefix, result and final from a successor", async () => {
  const f = await heldReplacementFixture();
  const final = deferred<{ text: string; unclear: boolean }>();
  const replacement = deferred<SceneDirection>();
  let latePrefix:
    | ((text: string, slow: boolean, action?: TowerSceneAction) => void)
    | undefined;
  f.transcriber.commit.mockReturnValueOnce(final.promise);
  f.director.act
    .mockResolvedValueOnce(staleReadbackDirection)
    .mockImplementationOnce((_context, _signal, onDialogue) => {
      latePrefix = onDialogue;
      return replacement.promise;
    });
  vi.useFakeTimers();
  try {
    f.capture();
    f.partial(staleHeldReadback);
    await vi.advanceTimersByTimeAsync(250);
    f.partial(correctedHeldReadback);
    await vi.advanceTimersByTimeAsync(62);
    f.release();
    await vi.advanceTimersByTimeAsync(1);
    expect(f.director.act).toHaveBeenCalledTimes(2);
    await f.session.endNative(f.op);
    expect(f.director.act.mock.calls[1][1].aborted).toBe(true);
    const successor = await f.session.startNative(f.provider, true);
    const synthesisCount = f.voice.synthesize.mock.calls.length;
    latePrefix?.("Readback correct.", false, "complete");
    replacement.resolve(completeReadbackDirection);
    final.resolve({ text: correctedHeldReadback, unclear: false });
    await vi.advanceTimersByTimeAsync(500);
    expect(f.director.act).toHaveBeenCalledTimes(2);
    expect(f.voice.synthesize).toHaveBeenCalledTimes(synthesisCount);
    expect(f.audio).not.toHaveBeenCalled();
    expect(f.done).not.toHaveBeenCalled();
    expect(f.session.nativeOperationId()).toBe(successor);
  } finally {
    vi.useRealTimers();
  }
});

it("synchronous retirement during transcription commit prevents release replacement", async () => {
  const f = await heldReplacementFixture();
  const final = deferred<{ text: string; unclear: boolean }>();
  let retirement: Promise<boolean> | undefined;
  f.transcriber.commit.mockImplementationOnce(() => {
    retirement = f.session.endNative(f.op);
    return final.promise;
  });
  f.director.act.mockResolvedValueOnce(staleReadbackDirection);
  vi.useFakeTimers();
  try {
    f.capture();
    f.partial(staleHeldReadback);
    await vi.advanceTimersByTimeAsync(250);
    f.partial(correctedHeldReadback);
    await vi.advanceTimersByTimeAsync(62);
    f.release();
    await retirement;
    final.resolve({ text: correctedHeldReadback, unclear: false });
    await vi.advanceTimersByTimeAsync(500);
    expect(f.director.act).toHaveBeenCalledTimes(1);
    expect(f.audio).not.toHaveBeenCalled();
  } finally {
    vi.useRealTimers();
  }
});

it("retains the first service failure across teardown and clears it on explicit reconnect", async () => {
  const f = await fixture();
  f.director.connect.mockRejectedValueOnce(new Error("SECRET credential"));
  await expect(f.provider.connect()).rejects.toThrow("SECRET credential");
  expect(f.provider.getStatus().error).toBe("TRAINING_DIRECTOR_UNAVAILABLE");
  expect(failureLog).toHaveBeenCalledWith(
    expect.objectContaining({
      service: "scenario_director",
      stage: "connect",
      reason: "request_failed",
      advisory: false,
    }),
    "Training service failure",
  );
  expect(JSON.stringify(failureLog.mock.calls)).not.toContain("SECRET");
  await f.provider.disconnect();
  expect(f.provider.getStatus().error).toBe("TRAINING_DIRECTOR_UNAVAILABLE");
  await f.provider.connect();
  expect(f.provider.getStatus().error).toBeUndefined();
});
it("reports MLX warmup failure as advisory without failing readiness", async () => {
  const f = await fixture(undefined, async () => {
    throw new Error("ROLE_VOICE_UNAVAILABLE");
  });
  expect(failureLog).toHaveBeenCalledWith(
    expect.objectContaining({
      service: "role_voice_mlx",
      stage: "warmup",
      advisory: true,
    }),
    "Training service failure",
  );
  expect(f.provider.getStatus().error).toBeUndefined();
});
it("reports private assessment failure without latching a public failure", async () => {
  const f = await fixture();
  await f.brief();
  f.assessor.assess.mockRejectedValue(new Error("SECRET private evidence"));
  f.setDirection(clearance);
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.done).toHaveBeenCalledTimes(2));
  expect(failureLog).toHaveBeenCalledWith(
    expect.objectContaining({
      service: "private_assessment",
      stage: "assessment",
      advisory: true,
    }),
    "Training service failure",
  );
  expect(f.provider.getStatus().error).toBeUndefined();
  expect(JSON.stringify(failureLog.mock.calls)).not.toContain("SECRET");
});
it("does not report a retired startup rejection as a service failure", async () => {
  const f = await fixture();
  const connecting = deferred<void>();
  f.director.connect.mockReturnValueOnce(connecting.promise);
  const pending = f.provider.connect();
  await f.provider.disconnect();
  connecting.reject(new Error("OPENAI_SETUP_FAILED"));
  await expect(pending).rejects.toThrow();
  expect(failureLog).not.toHaveBeenCalled();
  expect(f.provider.getStatus().error).toBeUndefined();
});

it("preserves MLX first-phrase failure before Director cancellation teardown", async () => {
  const f = await fixture();
  await f.brief();
  const full = deferred<SceneDirection>();
  f.voice.synthesize.mockRejectedValueOnce(
    new TypeError("SECRET connection", { cause: { code: "ECONNREFUSED" } }),
  );
  f.director.act.mockImplementationOnce((_context, signal, onDialogue) => {
    signal.addEventListener(
      "abort",
      () => full.reject(new Error("OPENAI_SETUP_FAILED")),
      { once: true },
    );
    onDialogue?.("Gunfighter One One,", false, "clearance");
    return full.promise;
  });
  f.setText(LESSON.initial);
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.provider.getStatus().state).toBe("idle"));
  expect(f.provider.getStatus().error).toBe("TRAINING_ROLE_VOICE_UNAVAILABLE");
  expect(failureLog.mock.calls[0][0]).toMatchObject({
    service: "role_voice_mlx",
    stage: "first_phrase",
  });
  expect(JSON.stringify(failureLog.mock.calls)).not.toContain("SECRET");
});

it("discarded matching Director candidate failure cannot masquerade as MLX failure", async () => {
  const f = await fixture();
  await f.brief();
  const candidate = deferred<SceneDirection>();
  f.director.act
    .mockReturnValueOnce(candidate.promise)
    .mockResolvedValueOnce(clearance);
  f.setText(LESSON.initial);
  f.capture();
  f.partial(LESSON.initial);
  await vi.waitFor(() => expect(f.director.act).toHaveBeenCalledTimes(2));
  f.release();
  await vi.waitFor(() =>
    expect((f.provider as any).turn.speculation.armed).toBe(true),
  );
  candidate.reject(new Error("OPENAI_SETUP_FAILED"));
  await vi.waitFor(() => expect(f.done).toHaveBeenCalledTimes(2));
  expect(f.provider.getStatus().error).toBeUndefined();
  expect(
    failureLog.mock.calls.filter(([metadata]) => !metadata.advisory),
  ).toHaveLength(0);
});
it.each([
  new Error("DIRECTOR_INVALID"),
  new SyntaxError("SECRET malformed tool output"),
])("classifies invalid Director output as an unsafe response rather than connection loss: %s", async (error) => {
  const f = await fixture();
  await f.brief();
  f.director.act.mockRejectedValue(error);
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.provider.getStatus().state).toBe("idle"));
  expect(f.provider.getStatus().error).toBe("TRAINING_RESPONSE_INVALID");
});

it("reports a changed live Director prefix as unsafe response without blaming MLX", async () => {
  const f = await fixture();
  await f.brief();
  const full = deferred<SceneDirection>();
  f.director.act.mockImplementationOnce((_context, _signal, onDialogue) => {
    onDialogue?.("Gunfighter One One", false, "clearance");
    onDialogue?.("Hornet One One", false, "clearance");
    return full.promise;
  });
  f.setText(LESSON.initial);
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.provider.getStatus().state).toBe("idle"));
  expect(f.provider.getStatus().error).toBe("TRAINING_RESPONSE_INVALID");
  expect(
    failureLog.mock.calls.some(
      ([metadata]) => metadata.service === "role_voice_mlx",
    ),
  ).toBe(false);
  full.resolve(clearance);
});

it.each([
  ["readback", "initial", LESSON.initial],
  [
    "readback",
    "readback",
    "Gunfighter One One, not cleared for takeoff, heading zero five zero.",
  ],
  ["complete", "readback", LESSON.readback],
] as const)("keeps established %s progression separate from unavailable %s review", async (stage, attemptStage, text) => {
  const f = await fixture();
  const scene = Reflect.get(f.provider, "scene");
  scene.stage = stage;
  scene.pending = null;
  const record = {
    turn: { operationId: f.op, utteranceId: 17, authorityEpoch: 1 },
    status: "unavailable",
    stage: attemptStage,
    finalTranscript: {
      text,
      unclear: false,
    },
    reference: { advisory: true, checks: [] },
  };
  Reflect.set(f.provider, "latestAssessment", record);
  f.setText("Review my latest attempt.");
  f.setDirection({
    action: "instructor",
    speaker: "instructor",
    context: "Review the latest attempt.",
    dialogue: "",
    slow: false,
  });
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.base.nativeTexts).toHaveLength(1));
  const state = JSON.parse(f.base.context!.state!);
  expect(state.scene).toMatchObject({ stage, pending: null });
  expect(state.latestAttempt).toMatchObject({
    status: "unavailable",
    turn: record.turn,
    finalTranscript: record.finalTranscript,
  });
  expect(state.latestAttempt.value).toBeUndefined();
  expect(state.latestAttempt.reference).toBeUndefined();
  const instructions = f.base.configuration!.instructions;
  expect(instructions).toContain(
    "Never say acceptance cannot be confirmed solely because private feedback is missing",
  );
  expect(instructions).toContain(
    "never promise a canceled or unavailable evaluation will arrive later",
  );
  expect(instructions).toContain(
    "When scene.stage=initial, do not infer acceptance merely from an attempted or interrupted clearance",
  );
  expect(instructions).toContain(
    "readback proves acceptance of a prior initial call, never acceptance of a later incorrect or unassessed readback",
  );
  expect(instructions).toContain(
    "Complete proves acceptance of a prior readback, never correctness of newer post-completion speech",
  );
  expect(scene.stage).toBe(stage);
  expect(Reflect.get(f.provider, "latestAssessment")).toBe(record);
});

it.each([
  ["initial", "brief"],
  ["readback", "brief"],
  ["initial", "clearance"],
  ["readback", "clearance"],
  ["initial", null],
  ["readback", null],
  ["complete", null],
] as const)("retains pending-delivery precedence for an Instructor review in %s/%s", async (stage, pending) => {
  const f = await fixture();
  const scene = Reflect.get(f.provider, "scene");
  scene.stage = stage;
  scene.pending = pending;
  f.setText("Review my latest attempt.");
  f.setDirection({
    action: "instructor",
    speaker: "instructor",
    context: "Answer the current review request without delivering a prompt.",
    dialogue: "",
    slow: false,
  });
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.base.nativeTexts).toHaveLength(1));
  const state = JSON.parse(f.base.context!.state!);
  expect(state.scene).toMatchObject({ stage, pending });
  expect(state.current).toEqual({
    text: "Review my latest attempt.",
    unclear: false,
  });
  expect(state.direction.action).toBe("instructor");
  expect(state.latestAttempt).toEqual({ status: "none" });
  expect(f.base.nativeTexts).toEqual(["Review my latest attempt."]);
  expect(f.voice.synthesize).not.toHaveBeenCalled();
  expect(scene.stage).toBe(stage);
  expect(scene.pending).toBe(pending);
  const instructions = f.base.configuration!.instructions;
  expect(instructions).toContain(
    "For action instructor, scene.pending takes precedence over scene.stage when suggesting the immediate next step",
  );
  expect(instructions).toContain(
    "pending=brief means first request and fully hear the complete briefing, even at readback stage",
  );
  expect(instructions).toContain(
    "pending=clearance means first fully hear the complete clearance, even at readback stage",
  );
  expect(instructions).toContain(
    "Only when pending=null may the stage-based radio task be the immediate next step",
  );
  expect(instructions).toContain(
    "Answer the current review or help request naturally without automatically delivering a briefing or clearance",
  );
  expect(instructions).toContain(
    "A pending replay does not erase a prior accepted scene event, but the currently pending replay still must be fully heard before the next initial-call or readback attempt",
  );
  expect(instructions).toContain(
    "A requested example or demonstration may describe that later radio task conditionally",
  );
});

it("grounds the Instructor briefing position outside the named runway without inventing a separate location", async () => {
  const f = await fixture();
  f.setText("Begin the drill.");
  f.capture();
  f.release();
  await vi.waitFor(() => expect(f.base.nativeTexts).toHaveLength(1));
  const context = JSON.parse(f.base.context!.state!);
  expect(context.direction.action).toBe("brief");
  expect(context.scene).toMatchObject({ stage: "initial", pending: "brief" });
  const instructions = f.base.configuration!.instructions;
  expect(instructions).toContain(
    "Holding short OF Runway Three One Left is the supplied position: outside the runway, before entering it",
  );
  expect(instructions).toContain(
    "Do not describe the starting position as on the runway, and do not invent a taxiway, intersection, or named holding point",
  );
  expect(instructions).toContain(
    "Position and runway are one relational fact, not two separate locations to invent",
  );
  expect(instructions).toContain("Speak naturally and concisely");
});

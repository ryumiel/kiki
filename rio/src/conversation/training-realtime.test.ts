import { afterEach, expect, it, vi } from "vitest";
import { DeterministicProvider } from "./deterministic";
import type { ScenarioDirector } from "./scenario-director";
import { ConversationSession } from "./session";
import { LESSON } from "./training-drill";
import { PersistentTrainingProvider } from "./training-realtime";

const sessions: ConversationSession[] = [];
afterEach(async () => {
  for (const s of sessions.splice(0)) await s.close();
});
async function fixture(
  director?: ScenarioDirector,
  voice?: import("./role-voice").RoleVoiceProvider,
) {
  const base = new DeterministicProvider(true);
  const context = vi.spyOn(base, "updateContext");
  const p = new PersistentTrainingProvider(base, director, voice);
  const dispatch = vi.fn();
  const audio = vi.fn(
    (_op: string, _output: number, _start: number, _pcm: Buffer) => true,
  );
  const done = vi.fn();
  const session = new ConversationSession(
    { sendToolRequest: dispatch },
    { nativeAudio: audio, nativeOutputDone: done },
    10000,
    "training",
  );
  sessions.push(session);
  const op = (await session.startNative(p, true))!;
  let utterance = 0;
  let response = 0;
  let current = "";
  let referenceProvided = false;
  const turn = () => {
    referenceProvided = false;
    expect(session.nativePress(op, ++utterance)).toBe(true);
    expect(session.nativeInput(op, utterance, 0, Buffer.alloc(960, 1))).toBe(
      true,
    );
    expect(session.nativeRelease(op, utterance, 480)).toBe(true);
  };
  const begin = () => {
    current = `response-${++response}`;
    expect(base.emitNativeResponse(op, current)).toBe(true);
    return current;
  };
  const tool = async (name: string, args: Record<string, unknown>) => {
    if (name === "training_reference") referenceProvided = true;
    const result = await base.proposeNative({
      operationId: op,
      responseId: current,
      callId: `call-${response}`,
      name,
      arguments: {
        utteranceId: utterance,
        authorityEpoch: base.lastNativeTurn!.authorityEpoch,
        ...args,
      },
    });
    expect(base.emitNativeGenerationDone(op, current)).toBe(true);
    return result ? JSON.parse(result.output) : null;
  };
  const say = (text: string, heard = true) => {
    begin();
    base.emitNativeTranscript(op, current, "rio", text, true);
    expect(
      base.emitNativeAudio(
        op,
        current,
        `item-${response}`,
        0,
        0,
        Buffer.alloc(960),
      ),
    ).toBe(true);
    expect(
      base.emitNativeGenerationDone(op, current, {
        itemId: `item-${response}`,
        contentIndex: 0,
        finalSamples: 480,
      }),
    ).toBe(true);
    expect(base.emitNativeOutputDone(op, current, 480)).toBe(true);
    if (heard)
      expect(
        session.nativePlayback(op, done.mock.calls.at(-1)![1], 480, "complete"),
      ).toBe(true);
  };
  const progress = async (action: string, assessment = "conversation") => {
    if (director && !referenceProvided) {
      await tool("training_reference", {
        text: "Begin the drill",
        unclear: false,
      });
      begin();
    }
    return tool("training_progress", {
      action,
      assessment,
      text: "Natural coaching summary",
      slow: false,
      reason: "Model decision",
    });
  };
  return {
    base,
    p,
    session,
    op,
    dispatch,
    audio,
    context,
    turn,
    begin,
    tool,
    say,
    progress,
    done,
  };
}
it("loads lesson at session startup and supplies context before every direct audio commit", async () => {
  const f = await fixture();
  expect(f.base.configuration?.instructions).toContain(LESSON.clearance);
  expect(f.base.configuration?.interpretationOnly).toBe(false);
  expect(f.base.configuration?.tools.map((t) => t.name)).toEqual([
    "training_reference",
    "training_progress",
  ]);
  f.turn();
  expect(f.context).toHaveBeenCalledOnce();
  const c = JSON.parse(f.context.mock.calls[0][0].state!);
  expect(c.training).toMatchObject({
    stage: "initial",
    pending: "brief",
    utteranceId: 1,
    digital_silence: false,
  });
  expect(f.base.nativeCommits).toBe(1);
});
it("streams direct replies, uses model progression over reference findings, and keeps Core isolated", async () => {
  const f = await fixture();
  f.turn();
  f.begin();
  expect(await f.progress("brief")).toMatchObject({
    accepted: true,
    prompt: LESSON.brief,
  });
  f.say(LESSON.brief);
  f.turn();
  f.begin();
  const reference = await f.tool("training_reference", {
    text: LESSON.initial.replace("ready for departure", "ready to depart"),
    unclear: false,
  });
  expect(reference.advisory).toBe(true);
  expect(reference.reference.unclear).toBe(true);
  f.begin();
  expect(await f.progress("clearance", "attempt")).toMatchObject({
    accepted: true,
  });
  f.say(LESSON.clearance);
  f.turn();
  f.begin();
  await f.tool("training_reference", {
    text: LESSON.readback.replace("cleared for takeoff", "cleared to take off"),
    unclear: false,
  });
  f.begin();
  expect(await f.progress("complete", "attempt")).toMatchObject({
    accepted: true,
    stage: "complete",
  });
  f.say("Good readback, you're finished.");
  f.turn();
  expect(
    JSON.parse(f.context.mock.calls.at(-1)![0].state!).training.stage,
  ).toBe("complete");
  f.begin();
  expect(await f.tool("execute_comm", {})).toMatchObject({
    reason: "TOOLS_DISABLED",
  });
  expect(f.dispatch).not.toHaveBeenCalled();
});
it("does not consume a pending prompt on tool-only completion, and rejects stale identities", async () => {
  const f = await fixture();
  f.turn();
  f.begin();
  expect(await f.progress("brief")).toMatchObject({ accepted: true });
  f.say("I'll give you the briefing.", false);
  // No measured completion means the brief stays pending.
  const next = JSON.parse(f.context.mock.calls.at(-1)![0].state!);
  expect(next.training.pending).toBe("brief");
  const rejected = await f.p.native.handleTrainingTool!({
    operationId: f.op,
    responseId: "stale",
    callId: "late",
    name: "training_progress",
    arguments: { utteranceId: 1, authorityEpoch: 1, action: "complete" },
  });
  expect(rejected).toBeNull();
});
it("uses provider cancellation and history reconciliation for PTT before first audio", async () => {
  const f = await fixture();
  const cancel = vi.spyOn(f.base, "cancelNativeResponse");
  f.turn();
  const response = f.begin();
  expect(f.session.nativePress(f.op, 2)).toBe(false);
  await vi.waitFor(() => expect(cancel).toHaveBeenCalledWith(response));
  expect(f.p.native.responseHistory).toBe("provider");
});

it("cannot advance from a tool result while the brief has not been heard", async () => {
  const f = await fixture();
  f.turn();
  f.begin();
  await f.tool("training_reference", { text: LESSON.initial, unclear: false });
  f.begin();
  expect(await f.progress("clearance", "attempt")).toMatchObject({
    accepted: false,
    pending: "brief",
    stage: "initial",
  });
  f.begin();
  expect(await f.progress("brief")).toMatchObject({ accepted: true });
  f.say(LESSON.brief);
  f.turn();
  expect(
    JSON.parse(f.context.mock.calls.at(-1)![0].state!).training.pending,
  ).toBeNull();
});
it("treats digital silence as unusable even when the advisory tool invents a complete call", async () => {
  const f = await fixture();
  expect(f.session.nativePress(f.op, 1)).toBe(true);
  f.session.nativeInput(f.op, 1, 0, Buffer.alloc(960));
  f.session.nativeRelease(f.op, 1, 480);
  const c = JSON.parse(f.context.mock.calls[0][0].state!).training;
  expect(c.digital_silence).toBe(true);
  const response = "silence-reference";
  f.base.emitNativeResponse(f.op, response);
  const result = await f.base.proposeNative({
    operationId: f.op,
    responseId: response,
    callId: "reference",
    name: "training_reference",
    arguments: {
      utteranceId: 1,
      authorityEpoch: c.authorityEpoch,
      text: LESSON.initial,
      unclear: false,
    },
  });
  expect(JSON.parse(result!.output).reference.unclear).toBe(true);
});
it("End and fresh Start reset the provider conversation and Host state", async () => {
  const f = await fixture();
  const disconnect = vi.spyOn(f.base, "disconnect");
  const connect = vi.spyOn(f.base, "connect");
  f.turn();
  f.begin();
  await f.progress("brief");
  f.say(LESSON.brief);
  await f.session.endNative(f.op);
  const op = (await f.session.startNative(f.p, true))!;
  expect(op).not.toBe(f.op);
  expect(disconnect).toHaveBeenCalled();
  expect(connect).toHaveBeenCalledOnce();
  f.session.nativePress(op, 1);
  f.session.nativeInput(op, 1, 0, Buffer.alloc(960, 1));
  f.session.nativeRelease(op, 1, 480);
  expect(
    JSON.parse(f.context.mock.calls.at(-1)![0].state!).training,
  ).toMatchObject({ stage: "initial", pending: "brief", latest: null });
});

function architecture() {
  const director = {
    connect: vi.fn(async () => {}),
    disconnect: vi.fn(async () => {}),
    direct: vi.fn(async (context: unknown, _signal: AbortSignal) => {
      const c = context as {
        phase: string;
        acceptedDecision?: { action: string };
      };
      return {
        speaker:
          c.acceptedDecision?.action === "clearance"
            ? ("tower" as const)
            : ("instructor" as const),
        context: "Trusted Fallon context",
        dialogue:
          c.acceptedDecision?.action === "clearance" ? LESSON.clearance : "",
      };
    }),
  };
  const voice = {
    synthesize: vi.fn(async (): Promise<Buffer> => Buffer.alloc(960, 4)),
  };
  return { director, voice };
}
it("Director supplies context each turn; gates private preambles and routes tower audio separately", async () => {
  const a = architecture();
  const f = await fixture(a.director, a.voice);
  f.turn();
  await vi.waitFor(() => expect(f.base.nativeCommits).toBe(1));
  f.begin();
  expect(
    f.base.emitNativeAudio(
      f.op,
      "response-1",
      "private-preamble",
      0,
      0,
      Buffer.alloc(960),
    ),
  ).toBe(true);
  expect(f.audio).not.toHaveBeenCalled();
  await f.tool("training_reference", {
    text: "Begin the drill",
    unclear: false,
  });
  f.begin();
  await f.progress("brief");
  f.say(LESSON.brief);
  f.turn();
  await vi.waitFor(() => expect(f.base.nativeCommits).toBe(2));
  f.begin();
  const privateReference = await f.tool("training_reference", {
    text: LESSON.initial.replace("ready for departure", "ready to depart"),
    unclear: false,
  });
  expect(privateReference.audioUnclear).toBe(false);
  expect(privateReference.reference.checks).toContainEqual({
    item: "Readiness",
    patternMatched: false,
    referencePhrase: "Ready for departure or ready for takeoff",
  });
  expect(privateReference.reference.unclear).toBeUndefined();
  expect(privateReference.reference.findings).toBeUndefined();
  expect(privateReference.reference.patternIncomplete).toBeUndefined();
  f.begin();
  const accepted = await f.progress("clearance", "attempt");
  expect(accepted).toMatchObject({
    accepted: true,
    direction: { speaker: "tower" },
  });
  await vi.waitFor(() => expect(a.voice.synthesize).toHaveBeenCalledOnce());
  await vi.waitFor(() => expect(f.done).toHaveBeenCalledTimes(2));
  expect(f.audio.mock.calls.at(-1)?.[0]).toBe(f.op);
  expect(f.audio.mock.calls.at(-1)![3]).toEqual(Buffer.alloc(960, 4));
  expect(
    f.session.nativePlayback(
      f.op,
      f.done.mock.calls.at(-1)![1],
      480,
      "complete",
    ),
  ).toBe(true);
  expect(f.dispatch).not.toHaveBeenCalled();
  expect(
    a.director.direct.mock.calls.filter(
      ([c]) => (c as { phase: string }).phase === "turn",
    ),
  ).toHaveLength(2);
  f.turn();
  await vi.waitFor(() => expect(f.base.nativeCommits).toBe(3));
  expect(
    JSON.parse(f.context.mock.calls.at(-1)![0].state!).training.stage,
  ).toBe("readback");
  expect(
    JSON.parse(f.context.mock.calls.at(-1)![0].state!).rolePlayback.status,
  ).toBe("complete");
});
it("End aborts synthesis and prevents late role output without replacing the voice", async () => {
  const a = architecture();
  let complete!: (pcm: Buffer) => void;
  a.voice.synthesize = vi.fn(
    () =>
      new Promise<Buffer>((resolve) => {
        complete = resolve;
      }),
  );
  const f = await fixture(a.director, a.voice);
  f.turn();
  await vi.waitFor(() => expect(f.base.nativeCommits).toBe(1));
  f.begin();
  await f.progress("brief");
  f.say(LESSON.brief);
  f.turn();
  await vi.waitFor(() => expect(f.base.nativeCommits).toBe(2));
  f.begin();
  await f.tool("training_reference", { text: LESSON.initial, unclear: false });
  f.begin();
  await f.progress("clearance", "attempt");
  await vi.waitFor(() => expect(a.voice.synthesize).toHaveBeenCalledOnce());
  const count = f.audio.mock.calls.length;
  await f.session.close();
  complete(Buffer.alloc(960));
  await new Promise((resolve) => setTimeout(resolve, 30));
  expect(f.audio).toHaveBeenCalledTimes(count);
  expect(a.director.disconnect).toHaveBeenCalled();
});
it("a pending Director turn can be interrupted before provider generation", async () => {
  const a = architecture();
  const f = await fixture(a.director, a.voice);
  let resolve!: (v: Awaited<ReturnType<ScenarioDirector["direct"]>>) => void;
  a.director.direct.mockImplementationOnce(
    () =>
      new Promise((r) => {
        resolve = r;
      }),
  );
  const append = vi.spyOn(f.base, "appendNativeInput");
  f.turn();
  await vi.waitFor(() => expect(a.director.direct).toHaveBeenCalledTimes(2));
  expect(f.session.nativePress(f.op, 2)).toBe(true);
  resolve({ speaker: "instructor", context: "stale", dialogue: "" });
  await Promise.resolve();
  await Promise.resolve();
  expect(f.base.nativeCommits).toBe(0);
  f.session.nativeInput(f.op, 2, 0, Buffer.alloc(960, 7));
  f.session.nativeRelease(f.op, 2, 480);
  await vi.waitFor(() => expect(f.base.nativeCommits).toBe(1));
  expect(append).toHaveBeenCalledExactlyOnceWith(Buffer.alloc(960, 7));
});

it("deletes suppressed Instructor audio with acknowledgment before retiring the response", async () => {
  const a = architecture();
  const f = await fixture(a.director, a.voice);
  let acknowledge!: () => void;
  const deletion = vi
    .spyOn(f.base, "removeNativePrivateItems")
    .mockImplementation(
      () =>
        new Promise<void>((resolve) => {
          acknowledge = resolve;
        }),
    );
  f.turn();
  await vi.waitFor(() => expect(f.base.nativeCommits).toBe(1));
  const response = f.begin();
  f.base.emitNativeTranscript(
    f.op,
    response,
    "rio",
    "Private assessment preamble",
    true,
  );
  f.base.emitNativeAudio(
    f.op,
    response,
    "private-item",
    0,
    0,
    Buffer.alloc(960),
  );
  // Output terminal can arrive before response.done on a real transport.
  expect(f.base.emitNativeOutputDone(f.op, response, 480)).toBe(true);
  expect(
    f.base.emitNativeGenerationDone(f.op, response, {
      itemId: "private-item",
      contentIndex: 0,
      finalSamples: 480,
    }),
  ).toBe(true);
  expect(deletion).toHaveBeenCalledWith(["private-item"]);
  expect(f.audio).not.toHaveBeenCalled();
  acknowledge();
  await Promise.resolve();
  await Promise.resolve();
  expect(f.session.nativePress(f.op, 2)).toBe(true);
});
it("rejects MLX failure and retires the Training operation without fallback speech", async () => {
  const a = architecture();
  a.voice.synthesize.mockRejectedValue(new Error("MLX offline"));
  const f = await fixture(a.director, a.voice);
  f.turn();
  await vi.waitFor(() => expect(f.base.nativeCommits).toBe(1));
  f.begin();
  await f.progress("brief");
  f.say(LESSON.brief);
  f.turn();
  await vi.waitFor(() => expect(f.base.nativeCommits).toBe(2));
  f.begin();
  await f.tool("training_reference", { text: LESSON.initial, unclear: false });
  f.begin();
  await f.progress("clearance", "attempt");
  await vi.waitFor(() => expect(a.director.disconnect).toHaveBeenCalled());
  expect(f.base.getStatus().state).not.toBe("connected");
  expect(f.done).toHaveBeenCalledTimes(1);
});

it("interrupts local role playback without cancelling or truncating Instructor items", async () => {
  const a = architecture();
  a.voice.synthesize.mockResolvedValue(Buffer.alloc(9600, 4));
  const f = await fixture(a.director, a.voice);
  f.turn();
  await vi.waitFor(() => expect(f.base.nativeCommits).toBe(1));
  f.begin();
  await f.progress("brief");
  f.say(LESSON.brief);
  f.turn();
  await vi.waitFor(() => expect(f.base.nativeCommits).toBe(2));
  f.begin();
  await f.tool("training_reference", { text: LESSON.initial, unclear: false });
  f.begin();
  await f.progress("clearance", "attempt");
  await vi.waitFor(() => expect(a.voice.synthesize).toHaveBeenCalledOnce());
  await vi.waitFor(() => expect(f.audio.mock.calls.length).toBeGreaterThan(1));
  const cancel = vi.spyOn(f.base, "cancelNativeResponse");
  const reconcile = vi.spyOn(f.base, "reconcileNativeHistory");
  const output = f.audio.mock.calls.at(-1)![1];
  expect(f.session.nativePress(f.op, 3, output, 0)).toBe(false);
  await vi.waitFor(() => expect(f.session.nativePress(f.op, 3)).toBe(true));
  expect(cancel).not.toHaveBeenCalled();
  expect(reconcile).not.toHaveBeenCalled();
  f.session.nativeInput(f.op, 3, 0, Buffer.alloc(960, 1));
  f.session.nativeRelease(f.op, 3, 480);
  await vi.waitFor(() => expect(f.base.nativeCommits).toBe(3));
  const c = JSON.parse(f.context.mock.calls.at(-1)![0].state!);
  expect(c.training.pending).toBe("clearance");
  expect(c.training.stage).toBe("initial");
  expect(c.rolePlayback.status).toBe("interrupted");
});

it("fresh Director startup receives no prior utterance, grading or role playback", async () => {
  const a = architecture();
  const f = await fixture(a.director, a.voice);
  f.turn();
  await vi.waitFor(() => expect(f.base.nativeCommits).toBe(1));
  f.begin();
  await f.tool("training_reference", {
    text: "Review my previous private attempt",
    unclear: false,
  });
  await f.session.endNative(f.op);
  expect(await f.session.startNative(f.p, true)).toBeTruthy();
  const startup = a.director.direct.mock.calls
    .filter(([c]) => (c as { phase: string }).phase === "startup")
    .at(-1)![0] as {
    interpreted: { text: string; unclear: boolean };
    training: { latest: unknown };
    rolePlayback: unknown;
  };
  expect(startup.interpreted).toEqual({ text: "", unclear: false });
  expect(startup.training.latest).toBeNull();
  expect(startup.rolePlayback).toBeNull();
});

it("prepares neutral Director context during capture and reuses it once on release", async () => {
  const a = architecture();
  const f = await fixture(a.director, a.voice);
  let ready!: (
    direction: Awaited<ReturnType<ScenarioDirector["direct"]>>,
  ) => void;
  a.director.direct.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        ready = resolve;
      }),
  );
  const append = vi.spyOn(f.base, "appendNativeInput");
  expect(f.session.nativePress(f.op, 1)).toBe(true);
  expect(a.director.direct).toHaveBeenCalledTimes(2);
  const preparation = a.director.direct.mock.calls[1];
  expect(preparation[0]).toMatchObject({
    phase: "turn",
    training: {
      utteranceId: 1,
      stage: "initial",
      pending: "brief",
      latest: null,
    },
    interpreted: { text: "", unclear: false },
  });
  expect(preparation[1].aborted).toBe(false);
  f.session.nativeInput(f.op, 1, 0, Buffer.alloc(960, 7));
  ready({
    speaker: "instructor",
    context: "Prepared scene: pending brief",
    dialogue: "",
  });
  await Promise.resolve();
  await Promise.resolve();
  expect(append).not.toHaveBeenCalled();
  expect(f.base.nativeCommits).toBe(0);
  expect(f.audio).not.toHaveBeenCalled();
  expect(f.session.nativeRelease(f.op, 1, 480)).toBe(true);
  await vi.waitFor(() => expect(f.base.nativeCommits).toBe(1));
  expect(a.director.direct).toHaveBeenCalledTimes(2);
  expect(preparation[1].aborted).toBe(false);
  expect(append).toHaveBeenCalledExactlyOnceWith(Buffer.alloc(960, 7));
  expect(JSON.parse(f.context.mock.calls.at(-1)![0].state!)).toMatchObject({
    training: { stage: "initial", pending: "brief", latest: null },
    director: { context: "Prepared scene: pending brief" },
  });
});
it("aborts capture preparation and fences late context from the next utterance and PCM", async () => {
  const a = architecture();
  const f = await fixture(a.director, a.voice);
  let stale!: (
    direction: Awaited<ReturnType<ScenarioDirector["direct"]>>,
  ) => void;
  a.director.direct.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        stale = resolve;
      }),
  );
  const append = vi.spyOn(f.base, "appendNativeInput");
  expect(f.session.nativePress(f.op, 1)).toBe(true);
  f.session.nativeInput(f.op, 1, 0, Buffer.alloc(960, 3));
  const signal = a.director.direct.mock.calls[1][1];
  expect(f.session.nativeAbortInput(f.op, 1)).toBe(true);
  await vi.waitFor(() => expect(signal.aborted).toBe(true));
  await vi.waitFor(() => expect(f.session.nativePress(f.op, 2)).toBe(true));
  f.session.nativeInput(f.op, 2, 0, Buffer.alloc(960, 7));
  f.session.nativeRelease(f.op, 2, 480);
  await vi.waitFor(() => expect(f.base.nativeCommits).toBe(1));
  stale({
    speaker: "instructor",
    context: "STALE prior capture",
    dialogue: "",
  });
  await Promise.resolve();
  await Promise.resolve();
  expect(f.base.nativeCommits).toBe(1);
  expect(append).toHaveBeenCalledExactlyOnceWith(Buffer.alloc(960, 7));
  expect(JSON.stringify(f.context.mock.calls)).not.toContain(
    "STALE prior capture",
  );
  expect(
    JSON.parse(f.context.mock.calls.at(-1)![0].state!).training,
  ).toMatchObject({
    utteranceId: 2,
    stage: "initial",
    pending: "brief",
    latest: null,
  });
});
it("End aborts capture preparation before release and cannot inject a late context", async () => {
  const a = architecture();
  const f = await fixture(a.director, a.voice);
  let stale!: (
    direction: Awaited<ReturnType<ScenarioDirector["direct"]>>,
  ) => void;
  a.director.direct.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        stale = resolve;
      }),
  );
  expect(f.session.nativePress(f.op, 1)).toBe(true);
  f.session.nativeInput(f.op, 1, 0, Buffer.alloc(960, 3));
  const signal = a.director.direct.mock.calls[1][1];
  const contexts = f.context.mock.calls.length;
  await f.session.endNative(f.op);
  expect(signal.aborted).toBe(true);
  stale({ speaker: "instructor", context: "STALE after End", dialogue: "" });
  await Promise.resolve();
  await Promise.resolve();
  expect(f.base.nativeCommits).toBe(0);
  expect(f.context).toHaveBeenCalledTimes(contexts);
});

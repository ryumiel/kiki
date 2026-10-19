import { afterEach, expect, it, vi } from "vitest";
import { DeterministicProvider } from "./deterministic";
import { ConversationSession } from "./session";
import { LESSON } from "./training-drill";
import { PersistentTrainingProvider } from "./training-realtime";

const sessions: ConversationSession[] = [];
afterEach(async () => {
  for (const s of sessions.splice(0)) await s.close();
});
async function fixture() {
  const base = new DeterministicProvider(true);
  const context = vi.spyOn(base, "updateContext");
  const p = new PersistentTrainingProvider(base);
  const dispatch = vi.fn();
  const audio = vi.fn(() => true);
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
  const turn = () => {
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
  const progress = (action: string, assessment = "conversation") =>
    tool("training_progress", {
      action,
      assessment,
      text: "Natural coaching summary",
      slow: false,
      reason: "Model decision",
    });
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

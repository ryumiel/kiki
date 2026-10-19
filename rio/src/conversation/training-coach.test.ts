import { afterEach, expect, it, vi } from "vitest";
import {
  RealtimeTrainingCoach,
  TrainingConversation,
  type TrainingDecision,
} from "./training-coach";
import { LESSON } from "./training-drill";

afterEach(() => vi.useRealTimers());
const decision = (
  action: TrainingDecision["action"],
  assessment: TrainingDecision["assessment"] = "conversation",
  text = "Let's work through that together.",
): TrainingDecision => ({
  action,
  assessment,
  text,
  slow: false,
  reason: "Model assessment of current turn.",
});
function atReadback() {
  const d = new TrainingConversation();
  d.heard(d.accept(d.context("Begin", false), decision("brief")));
  d.heard(
    d.accept(
      d.context(LESSON.initial, false),
      decision("clearance", "attempt"),
    ),
  );
  return d;
}
it("uses model progression even when the advisory checker disagrees, in both directions", () => {
  const d = atReadback();
  const equivalent = LESSON.readback.replace(
    "cleared for takeoff",
    "cleared to take off",
  );
  const c = d.context(equivalent, false);
  expect(c.current.reference.findings.some((f) => f.state !== "matched")).toBe(
    true,
  );
  const reply = d.accept(
    c,
    decision(
      "complete",
      "attempt",
      "That conveys all five items. Your drill is complete.",
    ),
  );
  expect(reply.text).toContain("all five items");
  expect(d.context("review", false).stage).toBe("complete");
  expect(d.context("review", false).latest?.decision.action).toBe("complete");
  const retry = atReadback();
  const perfect = retry.context(LESSON.readback, false);
  expect(
    perfect.current.reference.findings.every((f) => f.state === "matched"),
  ).toBe(true);
  retry.accept(
    perfect,
    decision("coach", "attempt", "Please repeat the full transmission."),
  );
  expect(retry.context("review", false).stage).toBe("readback");
});
it("enforces measured prompt prerequisites without turning advisory findings into a gate", () => {
  const d = new TrainingConversation();
  expect(() =>
    d.accept(
      d.context(LESSON.initial, false),
      decision("clearance", "attempt"),
    ),
  ).toThrow();
  const brief = d.accept(
    d.context("begin", false),
    decision("brief", "conversation", "Wrong facts"),
  );
  expect(brief.text).toBe(LESSON.brief);
  expect(() =>
    d.accept(
      d.context(LESSON.initial, false),
      decision("clearance", "attempt"),
    ),
  ).toThrow();
  d.heard(brief);
  const clearance = d.accept(
    d.context(LESSON.initial, false),
    decision("clearance", "attempt", "Heading 050"),
  );
  expect(clearance.text).toBe(LESSON.clearance);
  expect(() =>
    d.accept(
      d.context(LESSON.readback, false),
      decision("complete", "attempt"),
    ),
  ).toThrow();
  d.heard(clearance);
  expect(d.context("", false).stage).toBe("readback");
});
it("natural help and review preserve the latest attempt and a pending prompt", () => {
  const d = atReadback();
  d.accept(
    d.context("Gunfighter One One", false),
    decision("coach", "attempt", "Include the clearance items too."),
  );
  const repeat = d.accept(
    d.context("Repeat clearance", false),
    decision("clearance"),
  );
  const help = d.accept(
    d.context("Why do I read back the heading?", false),
    decision(
      "coach",
      "conversation",
      "It lets Tower confirm you understood the assigned direction.",
    ),
  );
  d.heard(help);
  const c = d.context("review", false);
  expect(c.pending).toBe("clearance");
  expect(c.latest?.text).toBe("Gunfighter One One");
  expect(c.conversation.at(-1)?.text).toContain("assigned direction");
  d.heard(repeat);
  expect(d.context("review", false).pending).toBeNull();
});
it("does not mark interrupted speech as heard and retains completed state", () => {
  const d = atReadback();
  const reply = d.accept(
    d.context(LESSON.readback, false),
    decision("complete", "attempt", "Good readback. You're finished."),
  );
  const c = d.context("review", false);
  expect(c.stage).toBe("complete");
  expect(c.conversation.some((t) => t.text === reply.text)).toBe(false);
  expect(() => d.accept(c, decision("brief"))).toThrow();
  expect(new TrainingConversation().context("review", false).latest).toBeNull();
});
it("does not allow known unintelligible input to progress, and isolates context snapshots", () => {
  const d = atReadback();
  expect(() =>
    d.accept(d.context("", true), decision("complete", "attempt")),
  ).toThrow();
  const unclear = decision("coach", "unclear", "Could you say that again?");
  d.accept(d.context("", true), unclear);
  const c = d.context("review", false);
  Object.defineProperty(c.lesson, "clearance", { value: "changed" });
  if (!c.latest) throw new Error("Missing latest attempt");
  c.latest.decision.action = "complete";
  expect(d.context("review", false).lesson.clearance).toBe(LESSON.clearance);
  expect(d.context("review", false).latest?.decision.action).toBe("coach");
});
it("bounds conversation history and keeps each current reference independent", () => {
  const d = atReadback();
  for (let i = 0; i < 20; i++)
    d.heard(d.accept(d.context(`question ${i}`, false), decision("coach")));
  const c = d.context("Gunfighter One One", false);
  expect(c.conversation).toHaveLength(8);
  expect(
    c.current.reference.findings.find((f) => f.item === "Heading")?.state,
  ).toBe("missing");
});
function transport() {
  const sent: Array<Record<string, unknown>> = [];
  const coach = new RealtimeTrainingCoach((e) => sent.push(e));
  const abort = new AbortController();
  const result = coach.decide(
    new TrainingConversation().context("Begin", false),
    abort.signal,
  );
  const request = sent[0].response as Record<string, unknown>;
  const metadata = request.metadata;
  const created = () =>
    coach.handle({
      type: "response.created",
      response: { id: "provider-coach", metadata },
    });
  const done = (value = decision("brief")) => ({
    type: "response.done",
    response: {
      id: "provider-coach",
      metadata,
      status: "completed",
      output: [
        {
          type: "function_call",
          name: "coach_training_turn",
          arguments: JSON.stringify(value),
        },
      ],
    },
  });
  return { sent, coach, abort, result, metadata, request, created, done };
}
it("accepts only one identified completed coaching function response", async () => {
  const f = transport();
  expect(f.sent[0].response).toMatchObject({
    conversation: "none",
    output_modalities: ["text"],
    tool_choice: { name: "coach_training_turn" },
  });
  expect(f.request.instructions).toContain("NOT an authoritative verdict");
  expect(f.coach.handle(f.done())).toBe(false);
  f.created();
  const stale = f.done();
  stale.response.id = "stale";
  expect(f.coach.handle(stale)).toBe(false);
  f.coach.handle(f.done());
  await expect(f.result).resolves.toEqual(decision("brief"));
  expect(f.coach.handle(f.done())).toBe(false);
});
it.each([
  "wrong tool",
  "extra output",
  "malformed decision",
  "failed response",
  "oversized arguments",
])("rejects %s", async (kind) => {
  const f = transport();
  const rejected = expect(f.result).rejects.toThrow();
  f.created();
  const event = f.done();
  if (kind === "wrong tool") event.response.output[0].name = "execute_comm";
  if (kind === "extra output")
    event.response.output.push(event.response.output[0]);
  if (kind === "malformed decision")
    event.response.output[0].arguments = '{"action":"complete"}';
  if (kind === "failed response") event.response.status = "failed";
  if (kind === "oversized arguments")
    event.response.output[0].arguments = "x".repeat(8193);
  f.coach.handle(event);
  await rejected;
  expect(f.sent.at(-1)).toEqual({
    type: "response.cancel",
    response_id: "provider-coach",
  });
});
it("aborts before creation, cancels late real IDs, and rejects late decisions", async () => {
  const f = transport();
  const rejected = expect(f.result).rejects.toThrow();
  f.abort.abort();
  await rejected;
  f.created();
  expect(f.sent.at(-1)).toEqual({
    type: "response.cancel",
    response_id: "provider-coach",
  });
  expect(f.coach.handle(f.done())).toBe(false);
});
it("bounds coaching latency and rejects on connection loss", async () => {
  vi.useFakeTimers();
  const f = transport();
  const rejected = expect(f.result).rejects.toThrow();
  f.created();
  await vi.advanceTimersByTimeAsync(20_000);
  await rejected;
  const next = f.coach.decide(
    new TrainingConversation().context("Begin", false),
    new AbortController().signal,
  );
  const stopped = expect(next).rejects.toThrow();
  f.coach.stop();
  await stopped;
});

it("discards private provider commentary alongside the one structured coaching decision", async () => {
  const f = transport();
  f.created();
  const e = f.done();
  const output = [
    {
      type: "message",
      role: "assistant",
      status: "completed",
      content: [
        { type: "output_text", text: "Private commentary: learner passed." },
      ],
    },
    ...e.response.output,
  ];
  f.coach.handle({ ...e, response: { ...e.response, output } });
  await expect(f.result).resolves.toEqual(decision("brief"));
});

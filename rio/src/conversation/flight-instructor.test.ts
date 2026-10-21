import { expect, it, vi } from "vitest";
import { RealtimeFlightInstructorAssessment } from "./flight-instructor";
import type { OpenAIProvider } from "./openai";
import {
  TRAINING_ACCEPTANCE_POLICY,
  trainingAdvisoryEvidence,
} from "./training-drill";

function fixture(result: unknown) {
  const configure = vi.fn();
  const requestText = vi.fn(
    async (_text: string, _signal: AbortSignal, _tool: string) =>
      JSON.stringify(result),
  );
  const provider = {
    configure,
    requestText,
    getStatus: () => ({ state: "connected" }),
  } as unknown as OpenAIProvider;
  return {
    configure,
    requestText,
    assessor: new RealtimeFlightInstructorAssessment(provider),
  };
}

it("clarifies orthographic equivalence without removing semantic checks or privacy", () => {
  const f = fixture({ summary: "Unused", result: "correct" });
  const instructions = f.configure.mock.calls[0][0].instructions as string;
  expect(instructions).toContain(
    "cleared to take off and cleared to takeoff both express cleared for takeoff",
  );
  expect(instructions).toContain(
    "a false patternMatched flag does not mean a required item is absent or wrong",
  );
  expect(instructions).toContain(
    "do not excuse negation, conflicting uncorrected facts, different values, or missing substantive items",
  );
  expect(instructions).toContain(JSON.stringify(TRAINING_ACCEPTANCE_POLICY));
  expect(instructions).toContain("no progression authority");
  expect(instructions).toContain("Never generate public speech");
});

it("preserves the real orthographic regression and advisory miss for model judgment", async () => {
  // A retained live run treated takeoff spacing as a substantive error.
  const transcript =
    "Gunfighter one one runway three one left, cleared to takeoff, heading zero four zero, departure three six zero point two.";
  const reference = trainingAdvisoryEvidence(transcript, "readback");
  expect(
    reference.checks.find((check) => check.item === "Takeoff"),
  ).toMatchObject({ patternMatched: false });
  const context = {
    phase: "released",
    finalTranscript: { text: transcript, unclear: false },
    scene: { stage: "readback", pending: null },
    reference,
  };
  const result = {
    summary:
      "The complete current transmission supplies the five required facts.",
    result: "correct" as const,
  };
  const f = fixture(result);
  const signal = new AbortController().signal;
  await expect(f.assessor.assess(context, signal)).resolves.toEqual(result);
  expect(f.requestText).toHaveBeenCalledExactlyOnceWith(
    JSON.stringify(context),
    signal,
    "private_assessment",
  );
});

it("preserves a substantive model concern even when every lexical pattern matches", async () => {
  const transcript =
    "Gunfighter One One, Runway Three One Left, not cleared for takeoff, heading zero four zero, Departure three six zero point two.";
  // Deliberately optimistic pattern observations must never override semantics.
  const observations = trainingAdvisoryEvidence(transcript, "readback");
  const reference = {
    ...observations,
    checks: observations.checks.map((check) => ({
      ...check,
      patternMatched: true,
    })),
  };
  const result = {
    summary: "The takeoff clearance was negated in the current readback.",
    result: "needs_practice" as const,
  };
  const f = fixture(result);
  await expect(
    f.assessor.assess(
      {
        phase: "released",
        finalTranscript: { text: transcript, unclear: false },
        reference,
      },
      new AbortController().signal,
    ),
  ).resolves.toEqual(result);
  expect(f.requestText).toHaveBeenCalledTimes(1);
});

it.each([
  "Begin the drill.",
  "Could you repeat the briefing?",
])("preserves conversation intent with absent radio patterns: %s", async (text) => {
  const result = {
    summary: "The learner requests briefing delivery, not a radio assessment.",
    result: "conversation" as const,
  };
  const f = fixture(result);
  const context = {
    phase: "released",
    scene: { stage: "initial", pending: null },
    finalTranscript: { text, unclear: false },
    reference: trainingAdvisoryEvidence(text, "initial"),
  };
  expect(context.reference.checks.every((check) => !check.patternMatched)).toBe(
    true,
  );
  await expect(
    f.assessor.assess(context, new AbortController().signal),
  ).resolves.toEqual(result);
  expect(JSON.parse(f.requestText.mock.calls[0][0])).toEqual(context);
  const instructions = f.configure.mock.calls[0][0].instructions as string;
  expect(instructions).toContain("before applying any radio-item checklist");
  expect(instructions).toContain(
    "absent radio items are not practice defects in these requests",
  );
  expect(instructions).toContain(
    "these examples are not an exhaustive phrase list",
  );
  expect(instructions).toContain(
    "Only actual radio attempts receive current-turn radio correctness assessment",
  );
});

it("preserves supplied uncertainty even when readable fragments suggest a request", async () => {
  const result = {
    summary:
      "The supplied final transcript is uncertain; current intent is not established.",
    result: "unclear" as const,
  };
  const f = fixture(result);
  const context = {
    phase: "released",
    scene: { stage: "initial", pending: "clearance" },
    finalTranscript: { text: "Could you repeat the clearance?", unclear: true },
    reference: trainingAdvisoryEvidence(
      "Could you repeat the clearance?",
      "initial",
      true,
    ),
  };
  await expect(
    f.assessor.assess(context, new AbortController().signal),
  ).resolves.toEqual(result);
  expect(JSON.parse(f.requestText.mock.calls[0][0])).toEqual(context);
  const instructions = f.configure.mock.calls[0][0].instructions as string;
  expect(instructions).toContain(
    "First inspect finalTranscript.unclear: when true, return result unclear",
  );
  expect(instructions).toContain(
    "Only when the supplied final transcript is clear, determine its communicative purpose",
  );
  expect(
    instructions.indexOf("First inspect finalTranscript.unclear"),
  ).toBeLessThan(
    instructions.indexOf("Only when the supplied final transcript is clear"),
  );
});

it("distinguishes affirmative clear-to-takeoff readbacks from questions and negation", async () => {
  const text =
    "Gunfighter one one, runway three one left, clear to takeoff, heading zero four zero, departure three six zero point two.";
  const context = {
    phase: "released",
    finalTranscript: { text, unclear: false },
    scene: { stage: "readback", pending: null },
    reference: trainingAdvisoryEvidence(text, "readback"),
  };
  const f = fixture({
    summary: "All five substantive readback facts are affirmatively supplied.",
    result: "correct",
  });
  await f.assessor.assess(context, new AbortController().signal);
  expect(JSON.parse(f.requestText.mock.calls[0][0])).toEqual(context);
  const instructions = f.configure.mock.calls[0][0].instructions as string;
  expect(instructions).toContain(
    "clear to takeoff, clear to take off, and clear for takeoff also express the same takeoff authorization",
  );
  expect(instructions).toContain(
    "A question asking whether takeoff is authorized, a negated authorization, or conflicting unretracted authorization is not an affirmative readback",
  );
});

it.each([
  {
    heading: "heading zero four zero, heading zero five zero",
    result: "unclear" as const,
    summary:
      "Two unretracted heading values leave the intended heading unresolved; clarify without a learner-error verdict.",
  },
  {
    heading: "heading zero four zero, heading zero five zero",
    takeoff: "not cleared for takeoff",
    result: "unclear" as const,
    summary:
      "Unresolved heading conflict takes precedence over the negated authorization; clarify without a learner-error verdict.",
  },
  {
    heading: "heading zero five zero, correction, heading zero four zero",
    result: "correct" as const,
    summary:
      "The explicit correction replaces the earlier heading and all current readback facts are supplied.",
  },
  {
    heading: "heading zero five zero",
    result: "needs_practice" as const,
    summary:
      "The one unambiguous heading value is wrong; the expected heading is zero four zero.",
  },
])("preserves semantic uncertainty and substantive errors independently of ASR clarity: $heading", async ({
  heading,
  takeoff = "cleared for takeoff",
  result,
  summary,
}) => {
  const text = `Gunfighter One One, Runway Three One Left, ${takeoff}, ${heading}, Departure three six zero point two.`;
  const context = {
    phase: "released",
    scene: { stage: "readback", pending: null },
    finalTranscript: { text, unclear: false },
    reference: trainingAdvisoryEvidence(text, "readback"),
  };
  const f = fixture({ summary, result });
  const signal = new AbortController().signal;
  await expect(f.assessor.assess(context, signal)).resolves.toEqual({
    summary,
    result,
  });
  expect(f.requestText).toHaveBeenCalledExactlyOnceWith(
    JSON.stringify(context),
    signal,
    "private_assessment",
  );
  const instructions = f.configure.mock.calls[0][0].instructions as string;
  expect(instructions).toContain(
    "return result unclear with a concise clarification summary, not needs_practice or a learner-error verdict, even when finalTranscript.unclear=false",
  );
  expect(instructions).toContain(
    "An explicit within-turn correction replaces the earlier value and removes that conflict",
  );
  expect(instructions).toContain(
    "Only when no unresolved conflicting values remain, assess a single unambiguous wrong value or clearly negated required authorization as needs_practice",
  );
  expect(instructions).toContain(
    "return unclear even if another item has a wrong value or negated authorization",
  );
  expect(instructions).not.toContain(
    "missing, wrong, negated or conflicting meaning",
  );
});

it.each([
  { result: ["correct"] },
  { result: ["needs_practice"] },
  { result: ["unclear"] },
  { result: ["conversation"] },
  { result: null },
  { result: 1 },
  { result: true },
  { result: {} },
  { result: "unsupported" },
])("rejects malformed assessment result $result", async ({ result }) => {
  const f = fixture({ summary: "Private evidence", result });
  await expect(
    f.assessor.assess({}, new AbortController().signal),
  ).rejects.toThrow("ASSESSMENT_INVALID");
});

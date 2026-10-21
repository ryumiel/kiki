import { createHash } from "node:crypto";
import { afterEach, expect, it, vi } from "vitest";
import type { OpenAIProvider } from "./openai";
import { RadioScenarioDirector } from "./scenario-director";
import { TrainingScene } from "./training-scene";

const timingLog = vi.hoisted(() => vi.fn());
vi.mock("../logging", () => ({ createLogger: () => ({ debug: timingLog }) }));
afterEach(() => timingLog.mockReset());

const instructorDirection = {
  action: "instructor",
  speaker: "instructor",
  slow: false,
  context: "Current request.",
  dialogue: "",
};

it.each([
  ["Begin the drill", "brief"],
  ["Help me", "brief"],
  ["Review my latest attempt", "brief"],
  ["Help me", "clearance"],
  ["Review my latest attempt", "clearance"],
])("describes request %s during pending %s without choosing learner intent", async (text, pending) => {
  const f = fixture(instructorDirection);
  const context = {
    phase: "released",
    scene: { stage: "initial", pending, recentConversation: [] },
    finalTranscript: { text, unclear: false },
    reference: { advisory: true, checks: [] },
  };
  const original = JSON.stringify(context);
  await expect(
    f.director.act(context, new AbortController().signal),
  ).resolves.toEqual(instructorDirection);
  const sent = JSON.parse(vi.mocked(f.provider.requestText).mock.calls[0][0]);
  expect(sent).toEqual({
    ...context,
    sceneProtocol: {
      pendingDelivery: {
        prompt: pending,
        action: pending,
        speaker: pending === "brief" ? "instructor" : "tower",
        scope: "complete_prompt",
        status: "not_fully_heard",
      },
      promptByAction: {
        brief: "brief",
        instructor: null,
        clearance: "clearance",
        clarify: null,
        complete: null,
      },
      briefingDelivery: {
        eligible: pending !== "clearance",
        preservesStage: "initial",
        taskAfterFullBriefingPlayback:
          pending === "clearance" ? null : "initial_call",
      },
      currentTransmission: null,
      transmissionScope: "one_current_turn",
      retryUnit: null,
    },
  });
  expect(JSON.stringify(context)).toBe(original);
  expect(sent.sceneProtocol).not.toHaveProperty("action");
});

it.each([
  ["initial", null, "initial_call"],
  ["initial", "clearance", null],
  ["readback", null, "readback"],
  ["readback", "clearance", null],
  ["readback", "brief", null],
  ["complete", null, null],
])("describes current retry scope for stage %s and pending %s", async (stage, pending, transmission) => {
  const f = fixture(instructorDirection);
  const context = {
    phase: "speculative",
    scene: {
      stage,
      pending,
      playback: { status: "interrupted", text: "Prior clearance" },
    },
    provisionalTranscript: { text: "Corrected retry", unclear: false },
    reference: { advisory: true, checks: [{ patternMatched: false }] },
  };
  await f.director.act(context, new AbortController().signal);
  const sent = JSON.parse(vi.mocked(f.provider.requestText).mock.calls[0][0]);
  expect(sent).toMatchObject(context);
  expect(sent.sceneProtocol).toMatchObject({
    pendingDelivery:
      pending === null
        ? null
        : {
            prompt: pending,
            action: pending,
            speaker: pending === "brief" ? "instructor" : "tower",
            scope: "complete_prompt",
            status: "not_fully_heard",
          },
    currentTransmission: transmission,
    retryUnit: transmission,
    transmissionScope: "one_current_turn",
  });
  if (stage !== "initial" || pending !== null)
    expect(sent.sceneProtocol).not.toHaveProperty("initialCallFacts");
  else
    expect(sent.sceneProtocol.initialCallFacts).toEqual([
      "recipient",
      "callsign",
      "holding_short",
      "runway",
      "readiness",
    ]);
});

it.each([
  null,
  [],
  "unknown",
  {},
  { phase: "startup", scene: { stage: "initial", pending: "brief" } },
  {
    phase: "unknown",
    finalTranscript: { text: "unchanged", unclear: false },
    scene: { stage: "readback", pending: null },
  },
  { phase: "released", scene: [] },
  { phase: "released", scene: { stage: "initial" } },
  { phase: "released", scene: { stage: "unknown", pending: null } },
  { phase: "released", scene: { stage: ["initial"], pending: null } },
  { phase: "released", scene: { stage: "initial", pending: "unknown" } },
])("preserves unknown or malformed scene serialization: %j", async (context) => {
  const f = fixture(instructorDirection);
  await f.director.act(context, new AbortController().signal);
  expect(vi.mocked(f.provider.requestText).mock.calls[0][0]).toBe(
    JSON.stringify(context),
  );
});

function fixture(result: Record<string, unknown>) {
  const configure = vi.fn();
  const provider = {
    configure,
    onHealth: vi.fn(),
    getStatus: () => ({ state: "connected" }),
    requestText: vi.fn(async () => JSON.stringify(result)),
  } as unknown as OpenAIProvider;
  return { configure, provider, director: new RadioScenarioDirector(provider) };
}

it("forwards a streamed dialogue prefix before the full direction completes", async () => {
  let finish!: () => void;
  const finished = new Promise<void>((resolve) => {
    finish = resolve;
  });
  const result = {
    action: "clearance",
    speaker: "tower",
    slow: false,
    context: "",
    dialogue:
      "Gunfighter One One, Runway Three One Left cleared for takeoff. Wind three zero zero at eight knots. After departure fly heading zero four zero, contact Departure on three six zero point two.",
  };
  const f = fixture(result);
  vi.mocked(f.provider.requestText).mockImplementation(
    async (_context, _signal, _tool, options) => {
      options?.onArguments?.(
        '{"action":"clearance","speaker":"tower","slow":false,"context":"","dialogue":"Gunfighter One One, Runway Three One Left cleared for takeoff.',
      );
      await finished;
      return JSON.stringify(result);
    },
  );
  const onDialogue = vi.fn();
  const direction = f.director.act(
    {
      phase: "released",
      scene: { stage: "initial", pending: null },
      finalTranscript: { text: "Ready for departure" },
    },
    new AbortController().signal,
    onDialogue,
  );
  expect(onDialogue).toHaveBeenCalledWith(
    "Gunfighter One One, Runway Three One Left cleared for takeoff.",
    false,
    "clearance",
  );
  finish();
  await expect(direction).resolves.toEqual(result);
});

it.each([
  {
    speaker: "instructor",
    dialogue: "Runway Three One Left cleared for takeoff.",
  },
  { speaker: "tower", dialogue: "" },
  { speaker: "tower", dialogue: "Say again.", internalReason: "private" },
])("retains final direction validation for malformed role output %j", async (changes) => {
  const f = fixture(
    Object.assign(
      {
        action: "clarify",
        speaker: "tower",
        slow: false,
        context: "",
        dialogue: "Say again your complete call.",
      },
      changes,
    ),
  );
  await expect(
    f.director.act({ phase: "released" }, new AbortController().signal),
  ).rejects.toThrow("DIRECTOR_INVALID");
});

it.each([
  "success",
  "callback-failure",
  "cancelled",
  "logger-throws",
])("records routing and dialogue timing with %s semantics preserved", async (kind) => {
  const result = {
    action: "clarify",
    speaker: "tower",
    slow: false,
    context: "",
    dialogue: "PRIVATE-DIALOGUE.",
  };
  const f = fixture(result);
  const controller = new AbortController();
  const prefix =
    '{"action":"clarify","speaker":"tower","slow":false,"context":"","dialogue":"';
  vi.mocked(f.provider.requestText).mockImplementation(
    async (_context, _signal, _tool, options) => {
      options?.onArguments?.(prefix);
      options?.onArguments?.(prefix + result.dialogue);
      if (kind === "cancelled") {
        controller.abort();
        throw new Error("CANCELLED");
      }
      return JSON.stringify(result);
    },
  );
  if (kind === "logger-throws")
    timingLog.mockImplementation(() => {
      throw new Error("LOGGER");
    });
  const onDialogue = vi.fn(() => {
    if (kind === "callback-failure") throw new Error("CALLBACK");
  });
  const context = {
    phase: "released",
    turn: { operationId: "op-routing", utteranceId: 2, authorityEpoch: 1 },
    scene: { stage: "initial", pending: null },
    finalTranscript: { text: "PRIVATE-TRANSCRIPT-é" },
  };
  const pending = f.director.act(context, controller.signal, onDialogue);
  if (kind === "callback-failure")
    await expect(pending).rejects.toThrow("CALLBACK");
  else if (kind === "cancelled")
    await expect(pending).rejects.toThrow("CANCELLED");
  else await expect(pending).resolves.toEqual(result);
  expect(onDialogue).toHaveBeenCalledWith("", false, "clarify");
  const calls = timingLog.mock.calls.filter(
    (call) => call[1] === "Scenario Director response timing",
  );
  expect(calls).toHaveLength(1);
  const metadata = calls[0][0];
  expect(metadata).toMatchObject({
    phase: "released",
    operationId: "op-routing",
    utteranceId: 2,
    authorityEpoch: 1,
    inputBytes: Buffer.byteLength(
      vi.mocked(f.provider.requestText).mock.calls[0][0],
    ),
    streaming: true,
    outcome:
      kind === "callback-failure"
        ? "failure"
        : kind === "cancelled"
          ? "cancelled"
          : "success",
  });
  expect(metadata.usableHeaderAfterBeginMs).toBeGreaterThanOrEqual(0);
  if (kind === "callback-failure")
    expect(metadata.firstDialogueAfterBeginMs).toBeNull();
  else
    expect(metadata.firstDialogueAfterBeginMs).toBeGreaterThanOrEqual(
      metadata.usableHeaderAfterBeginMs,
    );
  expect(metadata.settledAfterBeginMs).toBeGreaterThanOrEqual(
    metadata.usableHeaderAfterBeginMs,
  );
  expect(JSON.stringify(metadata)).not.toMatch(/PRIVATE|DIALOGUE/);
});

// Routing is model-owned; these assertions protect the narrow policy wording.
it("distinguishes briefing delivery and pending clearance repetition from information requests", () => {
  const f = fixture(instructorDirection);
  const instructions = f.configure.mock.calls[0][0].instructions as string;
  expect(instructions).toContain(
    "Current requests for information, help, review and explanations ALWAYS have priority over pending prompts",
  );
  expect(instructions).toContain(
    "an explicit request to begin the drill or repeat the briefing uses action brief, speaker instructor, even when phrased as a question.",
  );
  expect(instructions).toContain(
    "Action instructor does not deliver or complete a briefing.",
  );
  expect(instructions).toContain(
    "A clear request to repeat that clearance, even when phrased as a question, uses action clearance with speaker tower and the complete fixed clearance.",
  );
  expect(instructions).toContain(
    "While a clearance remains pending, current requests for information, help or review use instructor without consuming it; the next ordinary radio turn with clear current words uses clearance with the complete fixed clearance.",
  );
  expect(instructions).toContain(
    "if the supplied current transcript is marked unclear or its words are unclear, choose clarify/tower",
  );
  expect(instructions).toContain(
    "Current informational help/review requests retain their Instructor priority.",
  );
  expect(instructions).toContain(
    "Do not restart a completed scene; use Instructor for review/questions.",
  );
  expect(instructions).toContain(
    "After an incorrect or incomplete initial call or readback, ask for the complete initial call or readback again in one transmission",
  );
});

it("makes briefing action, heard state, and current readback semantics explicit without extra request fields", () => {
  const f = fixture(instructorDirection);
  const instructions = f.configure.mock.calls[0][0].instructions as string;
  expect(instructions).toContain(
    "never label their briefing as action instructor",
  );
  expect(instructions).toContain(
    "Repeating a briefing does not reset the host stage",
  );
  expect(instructions).toContain(
    "When scene.pending is null, the briefing has already been heard",
  );
  expect(instructions).toContain(
    "Never rebrief a wrong callsign or incomplete initial call after a heard briefing",
  );
  expect(instructions).toContain(
    "BOTH holding short AND Runway Three One Left",
  );
  expect(instructions).toContain(
    "All five correct in this one turn uses complete/tower",
  );
  expect(instructions).toContain(
    "cleared to takeoff versus cleared to take off versus cleared for takeoff",
  );
  expect(instructions).toContain(
    "never excuse a wrong number, negation, uncorrected conflicting values, unclear speech, or a substantive omission",
  );
});

it.each([
  ["initial", "Can you repeat the briefing?", "brief"],
  [
    "initial",
    "Navy Fallon Tower, Hornet One One, holding short Runway Three One Left, ready to depart",
    "clarify",
  ],
  ["readback", "Can you repeat the briefing?", "brief"],
  [
    "readback",
    "Gunfighter 1-1, Runway 31 Left, cleared to takeoff, heading 040, 360.2",
    "complete",
  ],
  [
    "readback",
    "Gunfighter One One, Runway Three One Left, NOT cleared for takeoff, heading zero four zero, three six zero point two",
    "clarify",
  ],
])("preserves current %s facts and exact words independently of prior review: %s", async (stage, text, action) => {
  const result = {
    action,
    speaker: action === "brief" ? "instructor" : "tower",
    slow: false,
    context: "",
    dialogue: action === "brief" ? "" : "Current scene response.",
  };
  const f = fixture(result);
  const context = {
    phase: "released",
    scene: {
      stage,
      pending: null,
      playback: {
        status: "complete",
        text: "Prior requested review, not a briefing.",
      },
      recentConversation: [{ role: "rio", text: "Prior requested review." }],
    },
    finalTranscript: { text, unclear: false },
  };
  const before = structuredClone(context);
  await expect(
    f.director.act(context, new AbortController().signal),
  ).resolves.toEqual(result);
  expect(f.provider.requestText).toHaveBeenCalledTimes(1);
  const sent = JSON.parse(vi.mocked(f.provider.requestText).mock.calls[0][0]);
  expect(sent.scene).toEqual(context.scene);
  expect(sent.finalTranscript).toEqual(context.finalTranscript);
  expect(sent.sceneProtocol).toMatchObject({
    pendingDelivery: null,
    currentTransmission: stage === "initial" ? "initial_call" : "readback",
    retryUnit: stage === "initial" ? "initial_call" : "readback",
  });
  expect(context).toEqual(before);
});

it("prioritizes lifecycle action eligibility over briefing intent and pending-clearance radio evaluation", () => {
  const f = fixture(instructorDirection);
  const instructions = f.configure.mock.calls[0][0].instructions as string;
  expect(instructions).toContain(
    "Apply host lifecycle eligibility FIRST, before request routing or initial/readback evaluation",
  );
  expect(instructions).toContain(
    "If scene.stage=complete, brief, clearance and complete are ineligible",
  );
  expect(instructions).toContain(
    "If scene.pending=clearance, brief is ineligible even for an explicit repeat-briefing request",
  );
  expect(instructions).toContain(
    "unclear words use clarify/tower first; clear current words use clearance/tower repeating the FULL fixed clearance BEFORE evaluating initial-call/readback correctness",
  );
  expect(instructions).toContain(
    "These pending-clearance rules also apply after intervening help/review",
  );
});

it.each([
  [
    "speculative",
    "initial",
    "clearance",
    "Gunfighter One One, runway Three One Left, cleared for takeoff, heading zero four zero, three six zero point two",
    false,
    "clearance",
  ],
  [
    "released",
    "initial",
    "clearance",
    "Repeat the briefing",
    false,
    "instructor",
  ],
  ["speculative", "complete", null, "Repeat the briefing", false, "instructor"],
  [
    "released",
    "initial",
    "clearance",
    "Uncertain radio words",
    true,
    "clarify",
  ],
])("preserves lifecycle evidence without overriding the model: %s %s/%s", async (phase, stage, pending, text, unclear, action) => {
  const result = {
    action,
    speaker: action === "instructor" ? "instructor" : "tower",
    slow: false,
    context: "",
    dialogue: action === "instructor" ? "" : "Current scene response.",
  };
  const f = fixture(result);
  const context = {
    phase,
    scene: {
      stage,
      pending,
      playback: {
        status: "interrupted",
        text: "Gunfighter One One, Navy Fallon Tower",
      },
    },
    ...(phase === "released"
      ? { finalTranscript: { text, unclear } }
      : { provisionalTranscript: { text, unclear } }),
  };
  const before = structuredClone(context);
  await expect(
    f.director.act(context, new AbortController().signal),
  ).resolves.toEqual(result);
  expect(f.provider.requestText).toHaveBeenCalledTimes(1);
  const sent = JSON.parse(vi.mocked(f.provider.requestText).mock.calls[0][0]);
  expect(sent).toMatchObject(context);
  expect(sent.sceneProtocol.pendingDelivery).toEqual(
    pending === null
      ? null
      : {
          prompt: "clearance",
          action: "clearance",
          speaker: "tower",
          scope: "complete_prompt",
          status: "not_fully_heard",
        },
  );
  expect(sent.sceneProtocol.currentTransmission).toBeNull();
  expect(context).toEqual(before);
});

it.each([
  "speculative",
  "released",
])("moves only the selected current transcript after all context in phase %s", async (phase) => {
  const f = fixture(instructorDirection);
  const selected =
    phase === "speculative" ? "provisionalTranscript" : "finalTranscript";
  const current = {
    text: "  Gunfighter one-one. Runway three-one left, cleared to takeoff. Heading zero four zero. Departure three six zero point two.  ",
    unclear: false,
  };
  const context = {
    phase,
    turn: { operationId: "ordered-turn", utteranceId: 8, authorityEpoch: 8 },
    [selected]: current,
    scene: {
      stage: "readback",
      pending: null,
      recentConversation: [
        {
          role: "pilot",
          text: "Repeat the briefing:",
          delivery: "submitted",
        },
        {
          role: "rio",
          text: "Full heard briefing. Give a complete readback.",
          delivery: "measured_complete",
        },
      ],
      playback: {
        text: "Full heard briefing. Give a complete readback.",
        status: "complete",
      },
    },
    reference: {
      advisory: true,
      checks: [{ item: "Takeoff", patternMatched: false }],
    },
  };
  const before = structuredClone(context);
  const signal = new AbortController().signal;
  await f.director.act(context, signal);
  const calls = vi.mocked(f.provider.requestText).mock.calls;
  expect(calls).toHaveLength(1);
  const wire = JSON.parse(calls[0][0]);
  const { sceneProtocol, ...originalData } = wire;
  expect(originalData).toEqual(context);
  expect(sceneProtocol).toEqual({
    pendingDelivery: null,
    promptByAction: {
      brief: "brief",
      instructor: null,
      clearance: "clearance",
      clarify: null,
      complete: null,
    },
    briefingDelivery: {
      eligible: true,
      preservesStage: "readback",
      taskAfterFullBriefingPlayback: "readback",
    },
    currentTransmission: "readback",
    transmissionScope: "one_current_turn",
    retryUnit: "readback",
  });
  expect(Object.keys(wire)).toEqual([
    ...Object.keys(context).filter((key) => key !== selected),
    "sceneProtocol",
    selected,
  ]);
  expect(wire[selected]).toEqual(current);
  expect(context).toEqual(before);
  expect(context[selected]).toBe(current);
  expect(calls[0][1]).toBe(signal);
  expect(calls[0][2]).toBe("radio_scene");
  expect(calls[0][3]?.isolated).toBe(true);
  expect(timingLog.mock.calls.at(-1)![0]).toMatchObject({
    phase,
    ...context.turn,
  });
});

it.each([
  { phase: "speculative" },
  { phase: "released" },
  { phase: "released", finalTranscript: null },
  { phase: "speculative", provisionalTranscript: [] },
  {
    phase: "released",
    finalTranscript: { text: "existing malformed context" },
  },
  {
    phase: "released",
    finalTranscript: { text: "selected", unclear: false },
    provisionalTranscript: { text: "other key retained", unclear: true },
  },
])("preserves baseline passthrough values without adding envelope validation: %j", async (context) => {
  const f = fixture(instructorDirection);
  const before = structuredClone(context);
  await expect(
    f.director.act(context, new AbortController().signal),
  ).resolves.toEqual(instructorDirection);
  expect(f.provider.requestText).toHaveBeenCalledTimes(1);
  expect(
    JSON.parse(vi.mocked(f.provider.requestText).mock.calls[0][0]),
  ).toEqual(context);
  expect(context).toEqual(before);
});

// Configuration identity only: actual model-output suppression requires measurement.
it("preserves the original semantic prompt and ends bounded clarifications with the tool-only contract", () => {
  const f = fixture(instructorDirection);
  const instructions = f.configure.mock.calls[0][0].instructions as string;
  const suffix =
    "\n\n" +
    "Your entire response must consist of exactly one radio_scene function call. Do not create separate assistant message items or text output before, alongside, or after that call, including empty assistant messages. Do not emit acknowledgements, commentary, progress narration, or preambles outside the function arguments. Keep the existing natural role dialogue and current Instructor handoff context in the dialogue and context tool fields; do not move preambles into those fields.";
  expect(instructions.endsWith(suffix)).toBe(true);
  expect(instructions.split(suffix)).toHaveLength(2);
  const semanticBody = instructions.split(
    "\n\nCurrent-request and useful-speech clarification:",
  )[0];
  // Frozen original production instructions, including the complete lesson/policy.
  expect(createHash("sha256").update(semanticBody).digest("hex")).toBe(
    "5da34a021c26f4797b33b700ba9fccda29612b5f36fc41a95eb481917e15c517",
  );
});

it("keeps review after help distinct from an unheard briefing delivery request", async () => {
  const f = fixture(instructorDirection);
  const context = {
    phase: "released",
    scene: {
      stage: "initial",
      pending: "brief",
      recentConversation: [
        { role: "rio", text: "A readback repeats a controller instruction." },
      ],
      playback: { status: "complete", text: "Prior help answer." },
    },
    finalTranscript: { text: "Review my latest attempt.", unclear: false },
  };
  await f.director.act(context, new AbortController().signal);
  const sent = JSON.parse(vi.mocked(f.provider.requestText).mock.calls[0][0]);
  expect(sent.scene).toEqual(context.scene);
  expect(sent.finalTranscript).toEqual(context.finalTranscript);
  const instructions = f.configure.mock.calls[0][0].instructions as string;
  expect(instructions).toContain(
    "A pending delivery never converts a review, help, or information request into a delivery request",
  );
  expect(instructions).toContain(
    "choose instructor, even if no radio attempt exists and earlier help was just answered",
  );
});

it("puts useful tower content after the callsign while retaining every fixed clearance fact", () => {
  const f = fixture(instructorDirection);
  const instructions = f.configure.mock.calls[0][0].instructions as string;
  expect(instructions).toContain(
    "place the operative Runway Three One Left takeoff clearance immediately after the callsign",
  );
  expect(instructions).toContain(
    "retain Navy Fallon Tower identity, wind three zero zero at eight knots, heading zero four zero after departure, and contact Departure on three six zero point two after departure in that same complete response",
  );
  expect(instructions).toContain(
    "put the concrete correction or request for a complete current-stage retry immediately after the callsign",
  );
  expect(instructions).toContain(
    "preserve the full-transmission retry requirement and do not demand an isolated field",
  );
  expect(instructions).toContain(
    "make the first substantive words the acceptance or completion",
  );
});

it.each(
  (["initial", "readback", "complete"] as const).flatMap((stage) =>
    ([null, "brief", "clearance"] as const).flatMap((pending) =>
      (["speculative", "released"] as const).map((phase) => ({
        stage,
        pending,
        phase,
      })),
    ),
  ),
)("describes briefing lifecycle eligibility from host state only: $stage/$pending/$phase", async ({
  stage,
  pending,
  phase,
}) => {
  const scene = new TrainingScene();
  scene.stage = stage;
  scene.pending = pending;
  const before = scene.context();
  const f = fixture(instructorDirection);
  const context = {
    phase,
    scene: before,
    [phase === "released" ? "finalTranscript" : "provisionalTranscript"]: {
      text: "Repeat the briefing:",
      unclear: false,
    },
  };
  const original = structuredClone(context);
  await expect(
    f.director.act(context, new AbortController().signal),
  ).resolves.toEqual(instructorDirection);
  const sent = JSON.parse(vi.mocked(f.provider.requestText).mock.calls[0][0]);
  const metadata = sent.sceneProtocol.briefingDelivery;
  expect(metadata).toEqual({
    eligible: stage !== "complete" && pending !== "clearance",
    preservesStage: stage,
    taskAfterFullBriefingPlayback:
      stage === "complete" || pending === "clearance"
        ? null
        : stage === "initial"
          ? "initial_call"
          : "readback",
  });
  const direction = {
    action: "brief" as const,
    speaker: "instructor" as const,
    context: "Repeat current-stage briefing.",
    dialogue: "",
    slow: false,
  };
  if (metadata.eligible) {
    expect(scene.accept(direction, false)).toBe("brief");
    expect(scene.stage).toBe(stage);
    expect(scene.pending).toBe("brief");
    scene.heard("brief", "A fully heard briefing.");
    expect(scene.stage).toBe(metadata.preservesStage);
    expect(scene.pending).toBe(null);
  } else {
    expect(() => scene.accept(direction, false)).toThrow("SCENE_BRIEF_INVALID");
    expect(scene.context()).toEqual(before);
  }
  expect(context).toEqual(original);
  expect(sent.sceneProtocol).not.toHaveProperty("action");
});

it.each([
  { scene: { stage: "unknown", pending: null } },
  { scene: { stage: "readback", pending: "unknown" } },
  { scene: { stage: "readback" } },
  { scene: null },
])("leaves unknown scene input unchanged without adding eligibility: %j", async (extra) => {
  const f = fixture(instructorDirection);
  const context = {
    phase: "released",
    ...extra,
    finalTranscript: { text: "Repeat the briefing.", unclear: false },
  };
  const before = structuredClone(context);
  await f.director.act(context, new AbortController().signal);
  const sent = JSON.parse(vi.mocked(f.provider.requestText).mock.calls[0][0]);
  expect(sent).toEqual(before);
  expect(sent).not.toHaveProperty("sceneProtocol");
  expect(context).toEqual(before);
});

it("keeps factual briefing eligibility separate from current request intent", () => {
  const f = fixture(instructorDirection);
  const instructions = f.configure.mock.calls[0][0].instructions as string;
  expect(instructions).toContain(
    "sceneProtocol.briefingDelivery reports host lifecycle eligibility only, never current learner intent",
  );
  expect(instructions).toContain(
    "A readback-stage task does not forbid an eligible explicit briefing replay",
  );
  expect(instructions).toContain(
    "Eligibility never turns help, review, or information into a delivery request",
  );
});

it("preserves holding-short relational meaning without requiring a literal preposition", async () => {
  const f = fixture(instructorDirection);
  const context = {
    phase: "released",
    scene: { stage: "initial", pending: null },
    finalTranscript: {
      text: "Navy Fallon Tower, Gunfighter One One, holding short Runway Three One Left, ready to depart.",
      unclear: false,
    },
  };
  await f.director.act(context, new AbortController().signal);
  const sent = JSON.parse(vi.mocked(f.provider.requestText).mock.calls[0][0]);
  expect(sent.finalTranscript).toEqual(context.finalTranscript);
  const instructions = f.configure.mock.calls[0][0].instructions as string;
  expect(instructions).toContain(
    "The lesson's starting position is holding short OF Runway Three One Left: outside the runway, before entering it",
  );
  expect(instructions).toContain(
    "Never describe this starting position as on the runway or invent a taxiway, intersection, or named holding point",
  );
  expect(instructions).toContain(
    "Judge the relational meaning of holding short, not the presence of a literal preposition",
  );
});

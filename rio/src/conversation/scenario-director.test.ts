import { afterEach, expect, it, vi } from "vitest";
import type { OpenAIProvider } from "./openai";
import { RadioScenarioDirector } from "./scenario-director";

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
    "When the scene is unfinished and no clearance is pending, choose action brief with speaker instructor if the learner asks to begin or repeat the briefing",
  );
  expect(instructions).toContain(
    "Action instructor does not deliver or complete a briefing.",
  );
  expect(instructions).toContain(
    "a clear request to repeat that clearance, even when phrased as a question, uses action clearance with speaker tower and the complete fixed clearance.",
  );
  expect(instructions).toContain(
    "While that clearance remains pending, current requests for information, help or review use instructor without consuming it; the next ordinary radio turn with clear current words uses clearance with the complete fixed clearance.",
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

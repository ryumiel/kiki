import { afterEach, expect, it, vi } from "vitest";
import type { OpenAIProvider } from "./openai";
import { RadioScenarioDirector } from "./scenario-director";

const timingLog = vi.hoisted(() => vi.fn());
vi.mock("../logging", () => ({ createLogger: () => ({ debug: timingLog }) }));
afterEach(() => timingLog.mockReset());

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
    { phase: "released", finalTranscript: { text: "Ready for departure" } },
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
    inputBytes: Buffer.byteLength(JSON.stringify(context)),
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

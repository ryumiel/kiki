import { expect, it, vi } from "vitest";
import type { OpenAIProvider } from "./openai";
import { RadioScenarioDirector } from "./scenario-director";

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

import { expect, it, vi } from "vitest";
import { RealtimeFlightInstructorAssessment } from "./flight-instructor";
import type { OpenAIProvider } from "./openai";
import { RadioScenarioDirector } from "./scenario-director";
import {
  TRAINING_ACCEPTANCE_POLICY,
  trainingAdvisoryEvidence,
} from "./training-drill";

it("configures both semantic roles with one private acceptance policy", () => {
  const configure = vi.fn();
  const provider = {
    configure,
    onHealth: vi.fn(),
  } as unknown as OpenAIProvider;
  new RadioScenarioDirector(provider);
  new RealtimeFlightInstructorAssessment(provider);
  const prompts = configure.mock.calls.map(([config]) => config.instructions);
  for (const prompt of prompts) {
    expect(prompt).toContain(JSON.stringify(TRAINING_ACCEPTANCE_POLICY));
    expect(prompt.toLowerCase()).toContain("private");
  }
  expect(prompts[0]).toContain("NOT a semantic verdict");
  expect(prompts[0]).toContain(
    "Re-evaluate each complete corrected retry independently",
  );
  expect(prompts[0]).toContain(
    "ask for the complete initial call or readback again in one transmission",
  );
  expect(prompts[0]).toContain("must not ask for that field alone");
  expect(TRAINING_ACCEPTANCE_POLICY.retryScope).toContain(
    "never request only that isolated field",
  );
  expect(prompts[1]).toContain("no progression authority");
});

it("sends the same private reference to both roles without creating another request", async () => {
  const transcript =
    "Roger, Gunfighter 11, runway 31 left, cleared for takeoff, heading 040, 360.2";
  const context = {
    phase: "released",
    finalTranscript: { text: transcript, unclear: false },
    scene: { stage: "readback" },
    reference: trainingAdvisoryEvidence(transcript, "readback"),
  };
  const requestText = vi.fn(async (_text, _signal, tool) =>
    JSON.stringify(
      tool === "radio_scene"
        ? {
            action: "complete",
            speaker: "tower",
            slow: false,
            context: "",
            dialogue: "Readback correct.",
          }
        : { result: "correct", summary: "All substantive items present." },
    ),
  );
  const provider = {
    configure: vi.fn(),
    onHealth: vi.fn(),
    requestText,
    getStatus: () => ({ state: "connected" }),
  } as unknown as OpenAIProvider;
  const director = new RadioScenarioDirector(provider);
  const assessor = new RealtimeFlightInstructorAssessment(provider);
  const signal = new AbortController().signal;
  await Promise.all([
    director.act(context, signal),
    assessor.assess(context, signal),
  ]);
  expect(requestText).toHaveBeenCalledTimes(2);
  for (const [input] of requestText.mock.calls)
    expect(JSON.parse(input)).toEqual(context);
});

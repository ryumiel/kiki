import { describe, expect, it } from "vitest";
import { conversationScenario } from "../../preview/conversationScenarios";
import { conversationDisplay } from "../components/conversationDisplay";
import type { ClientSnapshot } from "../contracts/ClientSnapshot";

describe("production conversation admission projection", () => {
  const baseline = conversationScenario("idle").client;
  const controls = { connecting: false, pressing: false, starting: false };
  it.each([
    "general",
    "training",
    "dcs",
  ] as const)("separates Start and PTT readiness in %s", (mode) => {
    const client = {
      ...baseline,
      conversation_mode: mode,
      core_applicable: mode === "dcs",
      core_ready: false,
    };
    for (const operation_active of [false, true])
      for (const provider_ready of [false, true]) {
        const state = conversationDisplay(
          { ...client, operation_active, provider_ready },
          false,
          true,
          { ...controls, pressing: true },
        );
        expect(state.canStart).toBe(!operation_active);
        expect(state.canTalk).toBe(operation_active && provider_ready);
        expect(state.requesting).toBe(operation_active && provider_ready);
        expect(state.transmitting).toBe(false);
        expect(state.controlHint).toBe(
          !operation_active
            ? "Start a session to use push-to-talk"
            : provider_ready
              ? "Keep holding to start transmitting"
              : "Session active. Voice provider unavailable.",
        );
      }
    expect(
      conversationDisplay(
        { ...client, operation_active: true, ptt_pressed: true },
        false,
        true,
        { ...controls, pressing: true },
      ),
    ).toMatchObject({
      transmitting: true,
      controlHint: "Release to stop transmitting",
    });
  });
  it("offers an explicit restore when General rejected input during active voice", () => {
    const client = {
      ...baseline,
      operation_active: true,
      provider_ready: true,
      general_definition_required: true,
    };
    expect(conversationDisplay(client, false, true, controls)).toMatchObject({
      canStart: true,
      canTalk: false,
      needsGeneralDefinition: true,
    });
    expect(
      conversationDisplay(
        { ...client, general_definition_required: undefined },
        false,
        true,
        controls,
      ),
    ).toMatchObject({ canStart: false, canTalk: true });
  });
  it("rejects every unknown or inconsistent mode/Core applicability pair", () => {
    for (const conversation_mode of [
      null,
      "general",
      "training",
      "dcs",
    ] as const)
      for (const core_applicable of [null, false, true]) {
        const expected =
          (conversation_mode === "dcs" && core_applicable === true) ||
          ((conversation_mode === "general" ||
            conversation_mode === "training") &&
            core_applicable === false);
        expect(
          conversationDisplay(
            { ...baseline, conversation_mode, core_applicable },
            false,
            true,
            controls,
          ).canStart,
        ).toBe(expected);
      }
  });
  it.each([
    ["service_ready", "Select Connect / Recover to reach Rio."],
    ["authorized", "Check Rio authorization, then select Connect / Recover."],
    ["input_ready", "Check input and output devices in Settings."],
    ["output_ready", "Check input and output devices in Settings."],
  ] as const)("requires %s for either control", (field, controlHint) => {
    const client: ClientSnapshot = {
      ...baseline,
      operation_active: true,
      provider_ready: false,
      [field]: false,
    };
    expect(conversationDisplay(client, false, true, controls)).toMatchObject({
      canStart: false,
      canTalk: false,
      controlHint,
    });
  });
  it.each([
    [null, false, true, {}, "Wait for client state."],
    [
      baseline,
      true,
      true,
      {},
      "Restart Kiki to apply the saved deployment mode.",
    ],
    [
      { ...baseline, restart_required: true },
      false,
      true,
      {},
      "Restart Kiki to apply the saved deployment mode.",
    ],
    [baseline, false, false, {}, "Return to Kiki to use the session controls."],
    [
      baseline,
      false,
      true,
      { connecting: true },
      "Wait for the Rio connection.",
    ],
    [
      baseline,
      false,
      true,
      { starting: true },
      "Wait for the session to start.",
    ],
    [
      null,
      false,
      false,
      { observation: "paused" },
      "Return to Kiki to resume client state observation.",
    ],
    [
      null,
      false,
      true,
      { observation: "unavailable" },
      "Client state unavailable. Check the recovery message above.",
    ],
    [
      null,
      false,
      true,
      { observation: "unavailable", canRetryObservation: true },
      "Client state unavailable. Select Retry.",
    ],
  ] as const)("fences unavailable controls and projects the next action (%#)", (client, restart, eligible, overrides, controlHint) => {
    expect(
      conversationDisplay(client, restart, eligible, {
        ...controls,
        ...overrides,
      }),
    ).toMatchObject({
      canStart: false,
      canTalk: false,
      controlHint,
    });
  });
});

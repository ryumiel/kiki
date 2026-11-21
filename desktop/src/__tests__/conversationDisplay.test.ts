import { describe, expect, it } from "vitest";
import { conversationScenario } from "../../preview/conversationScenarios";
import { conversationDisplay } from "../components/conversationDisplay";
import type { ClientSnapshot } from "../contracts/ClientSnapshot";

describe("production conversation admission projection", () => {
  const baseline = conversationScenario("idle").client;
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
          false,
          true,
        );
        expect(state.canStart).toBe(true);
        expect(state.canTalk).toBe(operation_active && provider_ready);
        expect(state.requesting).toBe(operation_active && provider_ready);
        expect(state.transmitting).toBe(false);
      }
    expect(
      conversationDisplay(
        { ...client, operation_active: true, ptt_pressed: true },
        false,
        true,
        false,
        true,
      ).transmitting,
    ).toBe(true);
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
            false,
            false,
          ).canStart,
        ).toBe(expected);
      }
  });
  it.each([
    "service_ready",
    "authorized",
    "input_ready",
    "output_ready",
  ] as const)("requires %s for either control", (field) => {
    const client: ClientSnapshot = {
      ...baseline,
      operation_active: true,
      [field]: false,
    };
    const state = conversationDisplay(client, false, true, false, true);
    expect(state.canStart).toBe(false);
    expect(state.canTalk).toBe(false);
  });
  it("fences missing observation, restart, foreground eligibility and pending Connect", () => {
    for (const [client, restart, eligible, pending] of [
      [null, false, true, false],
      [baseline, true, true, false],
      [{ ...baseline, restart_required: true }, false, true, false],
      [baseline, false, false, false],
      [baseline, false, true, true],
    ] as const) {
      const state = conversationDisplay(
        client,
        restart,
        eligible,
        pending,
        true,
      );
      expect(state.canStart).toBe(false);
      expect(state.canTalk).toBe(false);
    }
  });
});

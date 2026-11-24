import type { ConfigurationResource } from "../src/contracts/ConfigurationResource";
import type { LeaseStatus } from "../src/contracts/LeaseStatus";
import type { SettingsChoiceCategory } from "../src/contracts/SettingsChoiceCategory";
import type { SettingsChoices } from "../src/contracts/SettingsChoices";
import type { SettingsRead } from "../src/contracts/SettingsRead";
import { defaults } from "./defaults";

export const hostScenarioIds = [
  "healthy",
  "legacy-color",
  "partial",
  "unsupported",
  "mixed",
  "temporary",
  "binding-capture",
  "late-read",
] as const;
export type HostScenarioId = (typeof hostScenarioIds)[number];

/** Pure fresh fixtures; only the actual-host entry installs their transport. */
export function resourceRead(
  resource: ConfigurationResource,
  target: string,
  scenario?: string,
): SettingsRead {
  let document: SettingsRead["document"];
  switch (resource.resource) {
    case "runtime_settings":
      document = { kind: "runtime_settings", value: structuredClone(defaults) };
      if (scenario === "legacy-color")
        document.value.vr.style_overrides.bg_color = "legacy";
      break;
    case "runtime_environment":
      document = {
        kind: "runtime_environment",
        value: { KIKI_SCENARIO_TARGET: target },
      };
      break;
    case "aircraft_bindings":
      document = { kind: "aircraft_bindings", value: {} };
      break;
  }
  return { resource, document, revision: `${target}-1`, defaults: false };
}

export function choices(
  category: SettingsChoiceCategory,
  supported: boolean,
): SettingsChoices {
  return {
    category,
    generation: "scenario-1",
    admission_health: "available",
    supported_kinds: supported ? ["sample_playback"] : [],
    entries:
      category === "audio_input" || category === "audio_output"
        ? [
            {
              id: "device-1",
              label: "Scenario headset",
              is_default: true,
              availability: "available",
              saved_selection: { status: "name", name: "Native headset A" },
            },
            {
              id: "device-2",
              label: "Scenario headset",
              is_default: false,
              availability: "busy",
              saved_selection: { status: "name", name: "Native headset B" },
            },
            {
              id: "device-3",
              label: "Unplugged device",
              is_default: false,
              availability: "unavailable",
              saved_selection: { status: "ambiguous" },
            },
          ]
        : category === "voice_sample"
          ? [
              {
                id: "sample-1",
                label: "Scenario voice sample",
                is_default: true,
                availability: "available",
              },
            ]
          : [],
  };
}

export function playbackStatus(request: string): LeaseStatus {
  return {
    lease_id: "scenario-lease",
    acquire_request_id: request,
    kind: "sample_playback",
    state: "starting",
    outcome: "pending",
    reason: null,
    cleanup: "not_started",
    remaining_ms: 10000,
    maximum_remaining_ms: 10000,
    result: null,
  };
}

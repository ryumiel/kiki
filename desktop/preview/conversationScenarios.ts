import type { ClientSnapshot } from "../src/contracts/ClientSnapshot";

export const conversationScenarioIds = [
  "idle",
  "starting",
  "active",
  "requesting",
  "transmitting",
  "devices-unavailable",
  "service-unavailable",
  "provider-unavailable",
  "paused",
  "recovery",
  "cleanup-fault",
  "long-transcript",
] as const;
export type ConversationScenarioId = (typeof conversationScenarioIds)[number];

export function conversationScenario(id: ConversationScenarioId) {
  const client: ClientSnapshot = {
    endpoint: "tcp://127.0.0.1:7202",
    service_ready: true,
    authorized: true,
    provider_ready: true,
    input_ready: true,
    output_ready: true,
    core_ready: false,
    conversation_mode: "general",
    core_applicable: false,
    operation_active: [
      "active",
      "requesting",
      "transmitting",
      "provider-unavailable",
      "long-transcript",
    ].includes(id),
    operation_generation: 1,
    ptt_pressed: id === "transmitting",
    selected_input: "input",
    selected_output: "output",
    available_inputs: ["input"],
    available_outputs: ["output"],
    device_names: {},
    transcript: [
      { id: "pilot-1", role: "pilot", text: "Ready for the conversation." },
      { id: "rio-1", role: "rio", text: "Standing by." },
    ],
    observed_actions: [],
    recovery: "Observation current.",
    restart_required: false,
  };
  if (id === "devices-unavailable") client.input_ready = false;
  if (id === "service-unavailable") client.service_ready = false;
  if (id === "provider-unavailable") client.provider_ready = false;
  if (id === "long-transcript")
    client.transcript = Array.from({ length: 40 }, (_, index) => ({
      id: `line-${index}`,
      role: index % 2 ? "rio" : "pilot",
      text: `Message ${index}. ${"Long conversation text with a readable wrapping boundary. ".repeat(8)}`,
    }));
  return {
    client,
    starting: id === "starting",
    pressing: id === "requesting",
    paused: id === "paused",
    error:
      id === "cleanup-fault"
        ? "Cleanup failed; explicit recovery required."
        : null,
    recovery:
      id === "paused"
        ? "Native state observation paused."
        : id === "recovery"
          ? "Observation unavailable; retry explicitly."
          : client.recovery,
  };
}

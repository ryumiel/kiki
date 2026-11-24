import type { DcsObservationScreenProps } from "../src/components/DcsObservationScreen";
import type { RadioRecord } from "../src/contracts/generated-types";

export const dcsScenarioIds = [
  "no-target",
  "hydrating",
  "current",
  "stale",
  "disconnected",
  "failed",
  "runtime-unavailable",
  "state-unavailable",
  "partial-sources",
  "empty-sources",
  "rio-only",
  "empty-history",
  "truncated-history",
  "unknown-history",
  "blocked-action",
  "long-text",
] as const;
export type DcsScenarioId = (typeof dcsScenarioIds)[number];
export type DcsScenario = DcsObservationScreenProps["observation"];

function radioRecord(text: string): RadioRecord {
  return {
    record_id: "radio-1",
    capture_sequence: 1,
    captured_mono_ms: 100,
    mission_id: "preview-mission",
    association: "confirmed",
    sender: { communicator_id: "tower", label: "Tower" },
    receiver: { communicator_id: "pilot", label: "Pilot" },
    addressed_to: "pilot",
    player_revision: 1,
    upstream_event_id: null,
    text,
    original_text_bytes: text.length,
    text_state: "captured_final",
    audio_state: "not_observed",
    provenance: "dcs_radio_text",
  };
}

/** Fresh accepted data per mount; no observer, transport or parallel store. */
export function dcsScenario(id: DcsScenarioId): DcsScenario {
  const blocked = {
    kind: "tool_blocked",
    intent_id: "ATC.REQUEST_TAKEOFF",
    trace_id: "trace-1",
    blocked_reason: "Radio source unavailable",
    observed_at: "2026-01-01T00:00:00Z",
  };
  const scenario: DcsScenario = {
    status: "current",
    recovery: null,
    history: "complete_for_request",
    radio: [
      {
        id: "radio-1",
        source: "core",
        data: radioRecord("Tower: cleared for takeoff"),
      },
    ],
    actionHistory: {
      availability: "unknown",
      entries: [{ id: "blocked", source: "core", data: blocked }],
    },
    state: {
      runtime_ready: true,
      core_instance_id: "preview-core",
      mission_id: "preview-mission",
      flight: { phase: "Taxi", phase_confidence: 1 },
      ptt: { active_channel: "Pilot" },
      status: {
        dcs_bios: { connected: true, stale: false },
        vaicom_state: { connected: true, stale: false },
      },
      comms: {
        mission: {
          title: "Fallon departure",
          theatre: "Nevada",
          multiplayer: false,
        },
        player: {
          callsign: "Springfield 1-1",
          coalition: "blue",
          airborne: false,
        },
        radios: [
          {
            name: "AN/ARC-159",
            frequency_mhz: 251.125,
            modulation: "AM",
            guard: true,
          },
        ],
        roster_observed: true,
        recipients: {
          ATC: [
            { id_: 1, callsign: "Fallon Tower", type: "ATC", freq: 251.125 },
          ],
        },
      },
      capabilities: [
        {
          id: "ATC.REQUEST_TAKEOFF",
          kind: "comms",
          recipient_class: "ATC",
          callable: false,
          blocked_reason: "Radio source unavailable",
        },
        {
          id: "AWACS.BOGEY_DOPE",
          kind: "comms",
          recipient_class: "AWACS",
          callable: true,
        },
      ],
      transcript: [
        {
          speaker: "Pilot",
          text: "Request departure",
          timestamp: 1767225600000,
          is_final: true,
        },
        {
          speaker: "Kiki",
          text: "Departure request received",
          timestamp: 1767225601000,
          is_final: true,
        },
      ],
      voice: [
        {
          kind: "recognition_final",
          raw_transcript: "Request departure",
          recipient_class: "ATC",
          observed_at: "2026-01-01T00:00:00Z",
        },
      ],
      actions: [
        blocked,
        {
          kind: "tool_completed",
          intent_id: "ATC.REQUEST_TAKEOFF",
          trace_id: "trace-1",
        },
      ],
      telemetry: { aircraft: "F-14B", altitude_m: 1200 },
      processes: [{ name: "Core", state: "Running" }],
      audio: {
        capture_active: false,
        device_name: "Preview input",
        rms_level: 0.125,
        dropped_drain_chunks: 0,
        dropped_drain_chunks_16k: 0,
        error_flag: false,
        last_error: null,
        mixer_error_flag: false,
        mixer_last_error: null,
      },
    },
  };
  if (
    ["no-target", "hydrating", "stale", "disconnected", "failed"].includes(id)
  ) {
    scenario.status =
      id === "hydrating"
        ? "hydrating"
        : id === "stale"
          ? "stale"
          : "unavailable";
    scenario.state = null;
    scenario.radio = [];
    scenario.history = "unavailable";
    scenario.actionHistory = null;
    if (id === "no-target") scenario.recovery = "select-local-integration";
  }
  if (id === "runtime-unavailable") scenario.state = { runtime_ready: false };
  if (id === "state-unavailable")
    scenario.state = { runtime_ready: true, state_unavailable: true };
  if (id === "runtime-unavailable" || id === "state-unavailable") {
    scenario.radio = [];
    scenario.history = "unavailable";
    scenario.actionHistory = null;
  }
  if (id === "partial-sources" && scenario.state)
    scenario.state.status = {
      dcs_bios: { connected: true, stale: true },
      vaicom_state: { connected: false, stale: false },
      dcs_lua: { connected: true, stale: false },
      rio: { connected: true, stale: false },
    };
  if (id === "empty-sources" && scenario.state) scenario.state.status = {};
  if (id === "rio-only" && scenario.state)
    scenario.state.status = { rio: { connected: true, stale: false } };
  if (id === "empty-history" && scenario.state) {
    scenario.radio = [];
    scenario.state.transcript = [];
    scenario.state.voice = [];
    scenario.state.actions = [];
    scenario.actionHistory = { availability: "unknown", entries: [] };
  }
  if (id === "truncated-history") {
    scenario.history = "truncated";
    if (scenario.actionHistory)
      scenario.actionHistory.availability = "truncated";
  }
  if (id === "unknown-history") scenario.history = "unknown";
  if (id === "blocked-action" && scenario.state)
    scenario.state.actions = [blocked];
  if (id === "long-text" && scenario.state) {
    const long = "Long_observed_text_".repeat(80);
    scenario.radio[0].data = radioRecord(long);
    scenario.state.transcript = [
      { speaker: "Kiki", text: long, timestamp: 3, is_final: true },
    ];
    scenario.state.telemetry = { diagnostic: long };
    if (scenario.state.capabilities)
      scenario.state.capabilities[0].blocked_reason = long;
  }
  return scenario;
}

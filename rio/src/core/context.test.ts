import { describe, expect, it, vi } from "vitest";
import type { ContextSnapshot } from "../contracts/generated-types";
import {
  createContextSnapshotValidator,
  createToolSchemaValidator,
} from "../validation/tool-schema";
import { missionMatches, playerMatches } from "./context";
import { CoreStateClient } from "./state-client";

function contextFixture(
  player = 1,
  generation = 1,
  mission: string | null = "mission-1",
): ContextSnapshot {
  const binding = {
    core_instance_id: "core-1",
    generation,
    mission_id: mission,
    player_revision: player,
  };
  return {
    version: 1,
    context_protocol: 1,
    binding,
    lifecycle: {
      ...binding,
      status: mission ? "active" : "unknown",
      producer_epoch: mission ? "epoch-1" : null,
      reason: "confirmed",
      reference_revision: player,
    },
    observation_id: `core-1:${generation * 100 + player}`,
    aircraft: null,
    sources: [],
    reference_revision: player,
  };
}

describe("context binding contract", () => {
  it("withdraws state immediately and rejects buffered old-player publications", () => {
    const client = new CoreStateClient("http://127.0.0.1:1", { token: null });
    const receive = (frame: unknown) =>
      (
        client as unknown as { processRawEvent: (text: string) => void }
      ).processRawEvent(`data: ${JSON.stringify(frame)}`);
    const publish = (snapshot: ContextSnapshot, sequence: number) =>
      receive({
        type: "event",
        schema_version: "1.0.0",
        seq: sequence,
        snapshot_seq: sequence + 1,
        observed_at: null,
        source_epoch: { dcs_bios: 0, vaicom: 0, dcs_lua: 0 },
        binding: snapshot.binding,
        payload: {
          kind: "context_event",
          version: 1,
          core_instance_id: "core-1",
          event_sequence: sequence,
          event: { kind: "snapshot", snapshot },
        },
      });
    const telemetry = (snapshot: ContextSnapshot, altitude: number) =>
      receive({
        type: "telemetry",
        schema_version: "1.0.0",
        seq: 100,
        snapshot_seq: 100,
        observed_at: null,
        source_epoch: { dcs_bios: 0, vaicom: 0, dcs_lua: 0 },
        binding: snapshot.binding,
        payload: {
          bios: {},
          lua: { altitude_ft: altitude },
          derived: {
            phase: "Startup",
            phase_confidence: 0,
            power_state: "unknown",
          },
        },
      });
    const pilot = contextFixture();
    publish(pilot, 0);
    telemetry(pilot, 12345);
    expect(client.getState().lua.altitude_ft).toBe(12345);
    const rio = contextFixture(2);
    publish(rio, 1);
    expect(client.getState().lua.altitude_ft).toBeUndefined();
    telemetry(pilot, 99999);
    publish(pilot, 0);
    expect(client.getState().lua.altitude_ft).toBeUndefined();
    expect(client.getState().context?.binding.player_revision).toBe(2);
    telemetry(rio, 5000);
    expect(client.getState().lua.altitude_ft).toBe(5000);
  });
  it("separates mission reads from player actions and denies null equality", () => {
    const pilot = contextFixture().binding;
    const rio = contextFixture(2).binding;
    expect(missionMatches(pilot, rio)).toBe(true);
    expect(playerMatches(pilot, rio)).toBe(false);
    expect(missionMatches(pilot, contextFixture(1, 2).binding)).toBe(false);
    expect(
      missionMatches(
        contextFixture(1, 0, null).binding,
        contextFixture(1, 0, null).binding,
      ),
    ).toBe(false);
  });

  it("counts radio and snapshot context events in one stream sequence, resnapshotting only real gaps", () => {
    const client = new CoreStateClient("http://127.0.0.1:1");
    const internal = client as unknown as {
      processRawEvent(text: string): void;
      fetchFullState(): Promise<void>;
    };
    const fetch = vi.spyOn(internal, "fetchFullState").mockResolvedValue();
    const snapshot = contextFixture();
    const receive = (sequence: number, event: unknown) =>
      internal.processRawEvent(
        `data: ${JSON.stringify({
          type: "event",
          snapshot_seq: sequence,
          payload: {
            kind: "context_event",
            version: 1,
            core_instance_id: "core-1",
            event_sequence: sequence,
            event,
          },
        })}`,
      );
    const radio = {
      kind: "radio",
      record: {
        record_id: "core-1:1",
        capture_sequence: 1,
        captured_mono_ms: 0,
        mission_id: "mission-1",
        association: "confirmed",
        sender: { communicator_id: null, label: null },
        receiver: { communicator_id: null, label: null },
        addressed_to: "unknown",
        player_revision: null,
        upstream_event_id: null,
        text: "other traffic",
        original_text_bytes: 13,
        text_state: "captured_final",
        audio_state: "not_observed",
        provenance: "dcs_radio_text",
      },
    };
    receive(0, { kind: "snapshot", snapshot });
    receive(1, radio);
    receive(2, { kind: "snapshot", snapshot: contextFixture(2) });
    expect(fetch).not.toHaveBeenCalled();
    expect(client.getState().context?.binding.player_revision).toBe(2);
    receive(4, radio);
    expect(fetch).toHaveBeenCalledOnce();
  });

  it("validates strict snapshots and mandatory version-1 action binding", () => {
    const validate = createContextSnapshotValidator();
    expect(validate(contextFixture())).toBe(true);
    expect(validate({ ...contextFixture(), extra: true })).toBe(false);
    const utf8 = contextFixture();
    utf8.binding.core_instance_id = "é".repeat(65);
    expect(validate(utf8)).toBe(false);
    const tools = createToolSchemaValidator();
    const action = {
      version: "0.1.0",
      intent: "COMMS.TANKER_REQUEST_REFUEL",
      context_id: "rio-context-v1",
    };
    expect(tools.validateRequest(action)).toBe(false);
    expect(
      tools.validateRequest({
        ...action,
        expected_context: contextFixture().binding,
      }),
    ).toBe(true);
  });
});

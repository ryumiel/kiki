import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  buildStateContextPrompt,
  CoreStateClient,
  type EventFrame,
  normalizeUnifiedState,
  parseSseEvent,
  type StateCommsFrame,
  type StateDeltaFrame,
  type StatusFrame,
  type StreamFrame,
  type TelemetryFrame,
  type TelemetryPayload,
  type UnifiedState,
} from "./state-client";

const defaultPayload = (): TelemetryPayload => ({
  kinematics: {},
  engine: {},
  fuel: {},
  controls: {},
  systems: {},
  warnings: { warnings: {} },
  armament: { weapon_stations: [], cannon_shells: null },
  identity: {},
  power_state: "unknown",
  phase: { name: "startup", confidence: 0 },
  phase_confidence: 0,
});

type TestableCoreStateClient = {
  drainBuffer: (buffer: string) => string;
  handleFrame: (frame: StreamFrame) => void;
  processRawEvent: (eventText: string) => void;
  setConnected: (connected: boolean) => void;
  shouldReconnect: boolean;
};

describe("parseSseEvent", () => {
  it("parses id, event, and data fields", () => {
    const result = parseSseEvent(
      'id: 42\nevent: telemetry\ndata: {"type":"telemetry"}',
    );
    expect(result.id).toBe("42");
    expect(result.event).toBe("telemetry");
    expect(result.data).toBe('{"type":"telemetry"}');
  });

  it("concatenates multiple data lines with newline", () => {
    const result = parseSseEvent("data: line1\ndata: line2");
    expect(result.data).toBe("line1\nline2");
  });

  it("handles \\r\\n line endings", () => {
    const result = parseSseEvent("id: 1\r\ndata: hello\r\n");
    expect(result.id).toBe("1");
    expect(result.data).toBe("hello");
  });

  it("ignores SSE comment lines starting with ':'", () => {
    const result = parseSseEvent(": keepalive\ndata: hello");
    expect(result.data).toBe("hello");
  });

  it("returns undefined data when no data lines present", () => {
    const result = parseSseEvent("event: keepalive");
    expect(result.data).toBeUndefined();
  });
});

describe("CoreStateClient", () => {
  let client: CoreStateClient;

  const asTestClient = (): TestableCoreStateClient =>
    client as unknown as TestableCoreStateClient;

  beforeEach(() => {
    client = new CoreStateClient("http://localhost:7201");
  });

  describe("defaultState", () => {
    it("returns valid initial state with all sources disconnected", () => {
      const state = CoreStateClient.defaultState();
      expect(state.version).toBe("1.0.0");
      expect(state.revision).toBe(0);
      expect(state.snapshot.phase).toBe("unknown");
      expect(state.comms).toBeNull();
      expect(state.status.dcsBios.connected).toBe(false);
      expect(state.status.vaicomState.stale).toBe(true);
    });

    it("returns independent instances (no shared references)", () => {
      const a = CoreStateClient.defaultState();
      const b = CoreStateClient.defaultState();
      a.status.dcsBios.connected = true;
      expect(b.status.dcsBios.connected).toBe(false);
    });
  });

  describe("initial state", () => {
    it("starts with default state", () => {
      expect(client.getState().revision).toBe(0);
      expect(client.getState().snapshot.phase).toBe("unknown");
    });

    it("starts with empty event buffer", () => {
      expect(client.getRecentEvents()).toHaveLength(0);
    });

    it("starts disconnected", () => {
      expect(client.isConnected()).toBe(false);
    });

    it("starts with null lastSeq", () => {
      expect(client.getLastSeq()).toBeNull();
    });
  });

  describe("telemetry frame handling", () => {
    it("updates kinematics and phase from payload", () => {
      const stateChanges: UnifiedState[] = [];
      client.onStateChanged((s) => stateChanges.push(structuredClone(s)));

      const frame: TelemetryFrame = {
        type: "telemetry",
        schemaVersion: "1.0.0",
        seq: 1,
        snapshotSeq: null,
        observedAt: null,
        sourceEpoch: { dcsBios: 1, vaicom: 0, dcsLua: 0 },
        payload: {
          ...defaultPayload(),
          kinematics: { altitude_ft: 15000, ias_kts: 350 },
          phase: { name: "enroute", confidence: 0.95 },
          phase_confidence: 0.95,
        },
      };

      asTestClient().handleFrame(frame);

      const state = client.getState();
      expect(state.snapshot.kinematics).toEqual({
        altitude_ft: 15000,
        ias_kts: 350,
      });
      expect(state.snapshot.phase).toBe("enroute");
      expect(state.snapshot.phase_confidence).toBe(0.95);
      expect(state.revision).toBe(1);
      expect(stateChanges).toHaveLength(1);
    });

    it("each telemetry frame replaces state completely", () => {
      asTestClient().handleFrame({
        type: "telemetry",
        schemaVersion: "1.0.0",
        seq: 1,
        snapshotSeq: null,
        observedAt: null,
        sourceEpoch: { dcsBios: 1, vaicom: 0, dcsLua: 0 },
        payload: {
          ...defaultPayload(),
          phase: { name: "taxi", confidence: 0.9 },
          kinematics: { altitude_ft: 0 },
        },
      });

      asTestClient().handleFrame({
        type: "telemetry",
        schemaVersion: "1.0.0",
        seq: 2,
        snapshotSeq: null,
        observedAt: null,
        sourceEpoch: { dcsBios: 2, vaicom: 0, dcsLua: 0 },
        payload: {
          ...defaultPayload(),
          phase: { name: "takeoff", confidence: 0.85 },
          kinematics: { ias_kts: 120 },
        },
      });

      expect(client.getState().snapshot.phase).toBe("takeoff");
      expect(client.getState().snapshot.kinematics).toEqual({ ias_kts: 120 });
    });
  });

  describe("state frame handling", () => {
    it("updates comms from state frame payload", () => {
      const frame: StateCommsFrame = {
        type: "state",
        schemaVersion: "1.0.0",
        seq: 2,
        snapshotSeq: null,
        observedAt: null,
        sourceEpoch: { dcsBios: 0, vaicom: 1, dcsLua: 0 },
        payload: {
          kind: "comms",
          comms: {
            mission: { theatre: "Caucasus" },
            player: { callsign: "Sniper 1-1" },
            radios: [{ frequencyMhz: 127.5 }],
            recipients: { ATC: [{ id_: 1001, callsign: "Batumi Tower" }] },
          },
        },
      };

      asTestClient().handleFrame(frame);

      const state = client.getState();
      expect(state.comms).not.toBeNull();
      expect(state.comms?.mission).toEqual({ theatre: "Caucasus" });
      expect(state.comms?.player).toEqual({ callsign: "Sniper 1-1" });
      expect(state.comms?.radios).toHaveLength(1);
      expect(state.comms?.recipients.ATC).toHaveLength(1);
      expect(state.revision).toBe(1);
    });

    it("delta frame does not wipe comms state", () => {
      // First, set comms via a comms state frame
      const commsFrame: StateCommsFrame = {
        type: "state",
        schemaVersion: "1.0.0",
        seq: 1,
        snapshotSeq: null,
        observedAt: null,
        sourceEpoch: { dcsBios: 0, vaicom: 1, dcsLua: 0 },
        payload: {
          kind: "comms",
          comms: {
            mission: { theatre: "Caucasus" },
            player: { callsign: "Sniper 1-1" },
            radios: [{ frequencyMhz: 251.0 }],
            recipients: {},
          },
        },
      };
      asTestClient().handleFrame(commsFrame);
      expect(client.getState().comms).not.toBeNull();

      // Now send a delta state frame — comms must NOT be wiped
      const deltaFrame: StateDeltaFrame = {
        type: "state",
        schemaVersion: "1.0.0",
        seq: 2,
        snapshotSeq: null,
        observedAt: null,
        sourceEpoch: { dcsBios: 1, vaicom: 0, dcsLua: 0 },
        payload: {
          kind: "dcs_bios_delta",
          version: "1.0.0",
          aircraft: "F-14B",
          seq: 5,
          snapshotSeq: 11,
          epoch: 1,
          observedAt: "2026-02-15T12:00:01Z",
          ops: [{ op: "upsert", id: "ALT_FEET", value: 15000 }],
          checksum: null,
        },
      };
      asTestClient().handleFrame(deltaFrame);

      // comms must still be intact
      expect(client.getState().comms).not.toBeNull();
      expect(client.getState().comms?.player).toEqual({
        callsign: "Sniper 1-1",
      });
      // revision should NOT have incremented from the delta frame
      // (only comms frame increments)
      expect(client.getState().revision).toBe(1);
    });
  });

  describe("event frame handling", () => {
    it("buffers events and invokes callback", () => {
      const eventCallback = vi.fn();
      client.onEventReceived(eventCallback);

      const frame: EventFrame = {
        type: "event",
        schemaVersion: "1.0.0",
        seq: 3,
        snapshotSeq: null,
        observedAt: null,
        sourceEpoch: { dcsBios: 0, vaicom: 1, dcsLua: 0 },
        payload: {
          kind: "radio_message",
          observedAt: "2025-01-01T00:00:00Z",
          text: "Sniper 1-1, roger",
        },
      };

      asTestClient().handleFrame(frame);

      expect(client.getRecentEvents()).toHaveLength(1);
      expect(client.getRecentEvents()[0].frame.payload.kind).toBe(
        "radio_message",
      );
      expect(eventCallback).toHaveBeenCalledWith(frame);
    });

    it("evicts oldest events when buffer exceeds 50", () => {
      for (let i = 0; i < 55; i++) {
        asTestClient().handleFrame({
          type: "event",
          schemaVersion: "1.0.0",
          seq: i,
          snapshotSeq: null,
          observedAt: null,
          sourceEpoch: { dcsBios: 0, vaicom: 0, dcsLua: 0 },
          payload: {
            kind: "radio_message",
            observedAt: "2025-01-01T00:00:00Z",
          },
        } as EventFrame);
      }

      expect(client.getRecentEvents()).toHaveLength(50);
    });

    it("filters events by age via getRecentEvents(maxAgeMs)", () => {
      const now = Date.now();
      vi.spyOn(Date, "now")
        .mockReturnValueOnce(now - 10_000)
        .mockReturnValueOnce(now);

      asTestClient().handleFrame({
        type: "event",
        schemaVersion: "1.0.0",
        seq: 1,
        snapshotSeq: null,
        observedAt: null,
        sourceEpoch: { dcsBios: 0, vaicom: 0, dcsLua: 0 },
        payload: {
          kind: "radio_message",
          observedAt: "2025-01-01T00:00:00Z",
        },
      } as EventFrame);

      asTestClient().handleFrame({
        type: "event",
        schemaVersion: "1.0.0",
        seq: 2,
        snapshotSeq: null,
        observedAt: null,
        sourceEpoch: { dcsBios: 0, vaicom: 0, dcsLua: 0 },
        payload: {
          kind: "mission_start",
          observedAt: "2025-01-01T00:00:01Z",
        },
      } as EventFrame);

      vi.spyOn(Date, "now").mockReturnValue(now);
      expect(client.getRecentEvents(5000)).toHaveLength(1);
      expect(client.getRecentEvents(5000)[0].frame.payload.kind).toBe(
        "mission_start",
      );

      vi.restoreAllMocks();
    });
  });

  describe("status frame handling", () => {
    it("logs status frames without crashing", () => {
      const debugSpy = vi
        .spyOn(console, "debug")
        .mockImplementation(() => undefined);

      const frame: StatusFrame = {
        type: "status",
        schemaVersion: "1.0.0",
        seq: 10,
        snapshotSeq: null,
        observedAt: null,
        sourceEpoch: { dcsBios: 1, vaicom: 0, dcsLua: 0 },
        payload: { kind: "source_connected", source: "dcsBios" },
      };

      asTestClient().handleFrame(frame);

      expect(debugSpy).toHaveBeenCalledWith(
        expect.stringContaining("source_connected"),
      );
      debugSpy.mockRestore();
    });
  });

  describe("SSE parsing integration", () => {
    it("updates lastSeq from SSE id field", () => {
      const frame: TelemetryFrame = {
        type: "telemetry",
        schemaVersion: "1.0.0",
        seq: 42,
        snapshotSeq: null,
        observedAt: null,
        sourceEpoch: { dcsBios: 1, vaicom: 0, dcsLua: 0 },
        payload: {
          ...defaultPayload(),
          phase: { name: "enroute", confidence: 0.9 },
        },
      };

      asTestClient().processRawEvent(
        `id: 42\nevent: telemetry\ndata: ${JSON.stringify(frame)}`,
      );

      expect(client.getLastSeq()).toBe(42);
    });

    it("handles malformed JSON data gracefully", () => {
      const consoleSpy = vi
        .spyOn(console, "error")
        .mockImplementation(() => undefined);

      asTestClient().processRawEvent("id: 1\ndata: {invalid json}");

      expect(consoleSpy).toHaveBeenCalled();
      consoleSpy.mockRestore();
    });

    it("invokes frame callback on every parsed frame", () => {
      const frames: StreamFrame[] = [];
      client.onFrame((f) => frames.push(f));

      const frame: TelemetryFrame = {
        type: "telemetry",
        schemaVersion: "1.0.0",
        seq: 1,
        snapshotSeq: null,
        observedAt: null,
        sourceEpoch: { dcsBios: 1, vaicom: 0, dcsLua: 0 },
        payload: {
          ...defaultPayload(),
          phase: { name: "taxi", confidence: 0.8 },
        },
      };

      asTestClient().processRawEvent(
        `id: 1\nevent: telemetry\ndata: ${JSON.stringify(frame)}`,
      );

      expect(frames).toHaveLength(1);
      expect(frames[0].type).toBe("telemetry");
    });

    it("drains multiple events from a single buffer chunk", () => {
      const frames: StreamFrame[] = [];
      client.onFrame((f) => frames.push(f));

      const frame1: TelemetryFrame = {
        type: "telemetry",
        schemaVersion: "1.0.0",
        seq: 1,
        snapshotSeq: null,
        observedAt: null,
        sourceEpoch: { dcsBios: 1, vaicom: 0, dcsLua: 0 },
        payload: {
          ...defaultPayload(),
          phase: { name: "taxi", confidence: 0.8 },
        },
      };
      const frame2: TelemetryFrame = {
        type: "telemetry",
        schemaVersion: "1.0.0",
        seq: 2,
        snapshotSeq: null,
        observedAt: null,
        sourceEpoch: { dcsBios: 2, vaicom: 0, dcsLua: 0 },
        payload: {
          ...defaultPayload(),
          phase: { name: "takeoff", confidence: 0.85 },
        },
      };

      const raw =
        `id: 1\nevent: telemetry\ndata: ${JSON.stringify(frame1)}\n\n` +
        `id: 2\nevent: telemetry\ndata: ${JSON.stringify(frame2)}\n\n`;

      asTestClient().drainBuffer(raw);

      expect(frames).toHaveLength(2);
      expect(client.getState().snapshot.phase).toBe("takeoff");
      expect(client.getLastSeq()).toBe(2);
    });

    it("returns incomplete event text as remaining buffer", () => {
      const remaining = asTestClient().drainBuffer("id: 1\ndata: partial");
      expect(remaining).toBe("id: 1\ndata: partial");
    });
  });

  describe("connection callback", () => {
    it("invokes callback on connection state change", () => {
      const connectionChanges: boolean[] = [];
      client.onConnectionChanged((c) => connectionChanges.push(c));

      asTestClient().setConnected(true);
      asTestClient().setConnected(true);
      asTestClient().setConnected(false);

      expect(connectionChanges).toEqual([true, false]);
    });
  });

  describe("disconnect", () => {
    it("sets shouldReconnect to false and reports disconnected", () => {
      client.disconnect();
      expect(client.isConnected()).toBe(false);
      expect(asTestClient().shouldReconnect).toBe(false);
    });
  });
});

describe("normalizeUnifiedState", () => {
  it("fills missing comms with null", () => {
    const normalized = normalizeUnifiedState({
      version: "1.0.0",
      revision: 1,
      status: {
        dcsBios: { connected: false, stale: true, epoch: 0, lastSeenAt: null },
        vaicomState: {
          connected: false,
          stale: true,
          epoch: 0,
          lastSeenAt: null,
        },
        vaicomEvents: {
          connected: false,
          stale: true,
          epoch: 0,
          lastSeenAt: null,
        },
        dcsLua: { connected: false, stale: true, epoch: 0, lastSeenAt: null },
        agent: { connected: false, stale: true, epoch: 0, lastSeenAt: null },
      },
      snapshot: {
        kinematics: {},
        phase: "unknown",
        phase_confidence: 0,
      },
    });

    expect(normalized.comms).toBeNull();
  });
});

describe("buildStateContextPrompt", () => {
  it("returns empty string for default state", () => {
    expect(buildStateContextPrompt(CoreStateClient.defaultState())).toBe("");
  });

  it("includes flight phase when known", () => {
    const state = CoreStateClient.defaultState();
    state.snapshot.phase = "cruise";
    state.snapshot.phase_confidence = 0.9;

    const prompt = buildStateContextPrompt(state);
    expect(prompt).toContain("cruise");
    expect(prompt).toContain("90%");
  });

  it("includes kinematics when present", () => {
    const state = CoreStateClient.defaultState();
    state.snapshot.kinematics = {
      altitude_ft: 15000,
      ias_kts: 350,
      heading_rad: 270,
    };

    const prompt = buildStateContextPrompt(state);
    expect(prompt).toContain("15000");
    expect(prompt).toContain("350");
    expect(prompt).toContain("270");
  });

  it("includes comms data when present", () => {
    const state = CoreStateClient.defaultState();
    state.comms = {
      mission: {},
      player: { callsign: "Sniper 1-1" },
      radios: [{ frequencyMhz: 127.5 }],
      recipients: { ATC: [{ id_: 1001, callsign: "Batumi Tower" }] },
    };

    const prompt = buildStateContextPrompt(state);
    expect(prompt).toContain("Sniper 1-1");
    expect(prompt).toContain("127.5 MHz");
    expect(prompt).toContain("Available recipients: 1");
  });

  it("includes connected data sources", () => {
    const state = CoreStateClient.defaultState();
    state.status.dcsBios.connected = true;

    const prompt = buildStateContextPrompt(state);
    expect(prompt).toContain("DCS-BIOS");
  });

  it("starts with 'Current DCS state:' header when non-empty", () => {
    const state = CoreStateClient.defaultState();
    state.snapshot.phase = "startup";
    state.snapshot.phase_confidence = 0.8;

    const prompt = buildStateContextPrompt(state);
    expect(prompt.startsWith("Current DCS state:")).toBe(true);
  });
});

import http from "node:http";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  ContextSnapshot,
  QueryResult,
} from "../contracts/generated-types";
import { UNIFIED_STATE_VERSION } from "../contracts/index";
import { qualifyNavigationResult } from "../conversation/read-only-tools";
import type { ReconnectBackoff } from "../transport/reconnect-backoff";
import { ReadOnlyTurn } from "./context-query";

const mockLogger = vi.hoisted(() => ({
  info: vi.fn(),
  warn: vi.fn(),
  error: vi.fn(),
  debug: vi.fn(),
  fatal: vi.fn(),
}));

vi.mock("../logging", () => ({
  createLogger: () => mockLogger,
}));

vi.mock("node:http", () => ({
  default: { get: vi.fn() },
}));

vi.mock("../transport/token", () => ({
  reloadIpcToken: vi.fn(),
  loadIpcToken: vi.fn(),
  verifyToken: vi.fn(),
}));

import { reloadIpcToken } from "../transport/token";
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
  bios: {},
  lua: {},
  derived: { power_state: "unknown", phase: "Startup", phase_confidence: 0 },
});

const qualifiedState = () => {
  const state = CoreStateClient.defaultState();
  state.status.dcs_bios = { connected: true, stale: false, epoch: 1 };
  const gauges = {
    source: {
      profile_fingerprint: "test-profile",
      expected_aircraft: "F-14B",
      expected_dcs_version: "test-version",
      expected_sources: {},
      observed_fingerprints: {},
      exporter_matches: true,
      aircraft_matches: true,
    },
    unavailable_reason: null,
    outputs: (
      [
        [
          "PLT_FUEL_TOTAL_DISP",
          "ri-fuel-quantity",
          "lb",
          10000,
          "source-derived-qualified",
        ],
        [
          "PLT_AIRSPEED_NEEDLE",
          "lik-airspeed-mach",
          "knots IAS",
          250,
          "registered_scale",
        ],
      ] as const
    ).map(([identifier, component_id, units, reading, status]) => ({
      identifier,
      component_id,
      output_index: 0,
      output_spec: {},
      role: "current displayed indication",
      role_status: "source-supported",
      raw: null,
      export_fraction: null,
      draw_argument: null,
      argument_number: null,
      reading,
      units,
      status: String(status),
      reason: "Source-qualified fixture; optional getter absent",
    })),
  };
  return { ...state, gauges };
};

type TestableCoreStateClient = {
  drainBuffer: (buffer: string) => string;
  handleFrame: (frame: StreamFrame) => void;
  processRawEvent: (eventText: string) => void;
  setConnected: (connected: boolean) => void;
  markFatal: (reason: string) => void;
  backoff: ReconnectBackoff;
};

/**
 * Test-only helper: reach into ReconnectBackoff's private reconnectTimer
 * field to replicate the pre-refactor `internals.reconnectTimer !== null`
 * check, without widening the production class's public surface.
 */
function hasPendingReconnectTimer(backoff: ReconnectBackoff): boolean {
  return (
    (backoff as unknown as { reconnectTimer: unknown }).reconnectTimer !== null
  );
}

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
      expect(state.version).toBe(UNIFIED_STATE_VERSION);
      expect(state.revision).toBe(0);
      expect(state.snapshot.phase).toBe("");
      expect(state.derived.power_state).toBe("unknown");
      expect(state.comms).toBeUndefined();
      expect(state.status.dcs_bios.connected).toBe(false);
      expect(state.status.vaicom_state.stale).toBe(true);
    });

    it("uses the unified-state version for a newly constructed client", () => {
      expect(client.getState().version).toBe(UNIFIED_STATE_VERSION);
    });

    it("returns independent instances (no shared references)", () => {
      const a = CoreStateClient.defaultState();
      const b = CoreStateClient.defaultState();
      a.status.dcs_bios.connected = true;
      expect(b.status.dcs_bios.connected).toBe(false);
    });
  });

  describe("initial state", () => {
    it("starts with default state", () => {
      expect(client.getState().revision).toBe(0);
      expect(client.getState().snapshot.phase).toBe("");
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
    it.each([
      ["disconnect", true],
      ["fatal", true],
      ["disconnect", false],
      ["fatal", false],
    ])("withdraws cached gauge readings on %s (numeric=%s)", (failure, numeric) => {
      const frame: TelemetryFrame = {
        type: "telemetry",
        schema_version: "1.0.0",
        seq: 1,
        snapshot_seq: null,
        observed_at: null,
        source_epoch: { dcs_bios: 1, vaicom: 0, dcs_lua: 0 },
        payload: {
          ...defaultPayload(),
          gauges: {
            source: null,
            unavailable_reason: null,
            outputs: [
              {
                identifier: "PLT_HYD_PRESS_COMB",
                component_id: "hyd",
                output_index: 0,
                output_spec: {},
                role: "indication",
                role_status: "verified",
                raw: 32768,
                export_fraction: 0.5,
                draw_argument: 0.5,
                argument_number: 123,
                reading: numeric ? 2000 : null,
                categorical_state: "fixture_state",
                reading_bracket: numeric ? [1900, 2100] : null,
                units: "psi",
                status: "source-derived-renderer-checked",
                reason: "fixture",
              },
            ],
          },
        },
      };
      asTestClient().setConnected(true);
      asTestClient().handleFrame(frame);
      const changed = vi.fn();
      client.onStateChanged(changed);
      if (failure === "fatal") asTestClient().markFatal("test failure");
      else asTestClient().setConnected(false);
      const output = client.getState().gauges?.outputs[0];
      expect(output?.reading).toBeNull();
      expect(output?.categorical_state).toBeNull();
      expect(output?.reading_bracket).toBeNull();
      expect(output?.status).toBe("unavailable");
      expect(output?.raw).toBe(32768);
      expect(output?.units).toBe("psi");
      expect(changed).toHaveBeenCalledTimes(1);
    });

    it("replaces reconstructed readings and clears them for legacy telemetry", () => {
      const gauges = {
        source: null,
        outputs: [],
        unavailable_reason: "source mismatch",
      };
      const frame: TelemetryFrame = {
        type: "telemetry",
        schema_version: "1.0.0",
        seq: 1,
        snapshot_seq: null,
        observed_at: null,
        source_epoch: { dcs_bios: 1, vaicom: 0, dcs_lua: 0 },
        payload: { ...defaultPayload(), gauges },
      };
      asTestClient().handleFrame(frame);
      expect(client.getState().gauges).toEqual(gauges);
      asTestClient().handleFrame({
        ...frame,
        seq: 2,
        payload: defaultPayload(),
      });
      expect(client.getState().gauges?.unavailable_reason).toBe(
        "Core did not provide reconstructed readings",
      );
    });

    it("updates lua, bios, derived, and phase from payload", () => {
      const stateChanges: UnifiedState[] = [];
      client.onStateChanged((s) => stateChanges.push(structuredClone(s)));

      const frame: TelemetryFrame = {
        type: "telemetry",
        schema_version: "1.0.0",
        seq: 1,
        snapshot_seq: null,
        observed_at: null,
        source_epoch: { dcs_bios: 1, vaicom: 0, dcs_lua: 0 },
        payload: {
          ...defaultPayload(),
          lua: { altitude_ft: 15000, ias_kts: 350 },
          derived: {
            power_state: "running",
            phase: "Enroute",
            phase_confidence: 0.95,
          },
        },
      };

      asTestClient().handleFrame(frame);

      const state = client.getState();
      expect(state.lua).toEqual({ altitude_ft: 15000, ias_kts: 350 });
      expect(state.derived.phase).toBe("Enroute");
      expect(state.snapshot.phase).toBe("Enroute");
      expect(state.snapshot.phase_confidence).toBe(0.95);
      expect(state.revision).toBe(1);
      expect(stateChanges).toHaveLength(1);
    });

    it("snapshot.phase tracks derived.phase across consecutive telemetry frames", () => {
      asTestClient().handleFrame({
        type: "telemetry",
        schema_version: "1.0.0",
        seq: 1,
        snapshot_seq: null,
        observed_at: null,
        source_epoch: { dcs_bios: 1, vaicom: 0, dcs_lua: 0 },
        payload: {
          ...defaultPayload(),
          derived: {
            power_state: "running",
            phase: "Takeoff",
            phase_confidence: 0.8,
          },
        },
      });
      expect(client.getState().snapshot.phase).toBe("Takeoff");

      asTestClient().handleFrame({
        type: "telemetry",
        schema_version: "1.0.0",
        seq: 2,
        snapshot_seq: null,
        observed_at: null,
        source_epoch: { dcs_bios: 2, vaicom: 0, dcs_lua: 0 },
        payload: {
          ...defaultPayload(),
          derived: {
            power_state: "running",
            phase: "Bfm",
            phase_confidence: 0.9,
          },
        },
      });
      const state = client.getState();
      expect(state.snapshot.phase).toBe("Bfm");
      expect(state.derived.phase).toBe("Bfm");
      expect(state.snapshot.phase_confidence).toBe(0.9);
      expect(state.derived.phase_confidence).toBe(0.9);
    });

    it("each telemetry frame replaces state completely", () => {
      asTestClient().handleFrame({
        type: "telemetry",
        schema_version: "1.0.0",
        seq: 1,
        snapshot_seq: null,
        observed_at: null,
        source_epoch: { dcs_bios: 1, vaicom: 0, dcs_lua: 0 },
        payload: {
          ...defaultPayload(),
          lua: { altitude_ft: 0 },
        },
      });

      asTestClient().handleFrame({
        type: "telemetry",
        schema_version: "1.0.0",
        seq: 2,
        snapshot_seq: null,
        observed_at: null,
        source_epoch: { dcs_bios: 2, vaicom: 0, dcs_lua: 0 },
        payload: {
          ...defaultPayload(),
          lua: { ias_kts: 120 },
        },
      });

      expect(client.getState().lua).toEqual({ ias_kts: 120 });
    });
  });

  describe("state frame handling", () => {
    it("preserves roster observation on snapshots and replaces it on each comms frame", () => {
      const baseline = CoreStateClient.defaultState();
      const empty = {
        mission: { theatre: "Test" },
        player: {},
        radios: [],
        recipients: {},
      };
      const observations = [
        { roster_observed: true },
        { roster_observed: false },
        {},
      ];
      for (const [index, observation] of observations.entries()) {
        const comms = { ...empty, ...observation };
        expect(
          normalizeUnifiedState({ ...baseline, comms }).comms,
        ).toStrictEqual(comms);
        const frame: StateCommsFrame = {
          type: "state",
          schema_version: "1.0.0",
          seq: index + 1,
          snapshot_seq: null,
          observed_at: null,
          source_epoch: { dcs_bios: 0, vaicom: 1, dcs_lua: 0 },
          payload: { kind: "comms", comms },
        };
        asTestClient().handleFrame(frame);
        expect(client.getState().comms).toStrictEqual(comms);
      }
    });

    it("updates comms from state frame payload", () => {
      const frame: StateCommsFrame = {
        type: "state",
        schema_version: "1.0.0",
        seq: 2,
        snapshot_seq: null,
        observed_at: null,
        source_epoch: { dcs_bios: 0, vaicom: 1, dcs_lua: 0 },
        payload: {
          kind: "comms",
          comms: {
            mission: { theatre: "Caucasus" },
            player: { callsign: "Sniper 1-1" },
            radios: [{ frequency_mhz: 127.5 }],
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
        schema_version: "1.0.0",
        seq: 1,
        snapshot_seq: null,
        observed_at: null,
        source_epoch: { dcs_bios: 0, vaicom: 1, dcs_lua: 0 },
        payload: {
          kind: "comms",
          comms: {
            mission: { theatre: "Caucasus" },
            player: { callsign: "Sniper 1-1" },
            radios: [{ frequency_mhz: 251.0 }],
            recipients: {},
          },
        },
      };
      asTestClient().handleFrame(commsFrame);
      expect(client.getState().comms).not.toBeNull();

      // Now send a delta state frame — comms must NOT be wiped
      const deltaFrame: StateDeltaFrame = {
        type: "state",
        schema_version: "1.0.0",
        seq: 2,
        snapshot_seq: null,
        observed_at: null,
        source_epoch: { dcs_bios: 1, vaicom: 0, dcs_lua: 0 },
        payload: {
          kind: "dcs_bios_delta",
          version: "1.0.0",
          aircraft: "F-14B",
          seq: 5,
          snapshot_seq: 11,
          epoch: 1,
          observed_at: "2026-02-15T12:00:01Z",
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
        schema_version: "1.0.0",
        seq: 3,
        snapshot_seq: null,
        observed_at: null,
        source_epoch: { dcs_bios: 0, vaicom: 1, dcs_lua: 0 },
        payload: {
          kind: "radio_message",
          observed_at: "2025-01-01T00:00:00Z",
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
          schema_version: "1.0.0",
          seq: i,
          snapshot_seq: null,
          observed_at: null,
          source_epoch: { dcs_bios: 0, vaicom: 0, dcs_lua: 0 },
          payload: {
            kind: "radio_message",
            observed_at: "2025-01-01T00:00:00Z",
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
        schema_version: "1.0.0",
        seq: 1,
        snapshot_seq: null,
        observed_at: null,
        source_epoch: { dcs_bios: 0, vaicom: 0, dcs_lua: 0 },
        payload: {
          kind: "radio_message",
          observed_at: "2025-01-01T00:00:00Z",
        },
      } as EventFrame);

      asTestClient().handleFrame({
        type: "event",
        schema_version: "1.0.0",
        seq: 2,
        snapshot_seq: null,
        observed_at: null,
        source_epoch: { dcs_bios: 0, vaicom: 0, dcs_lua: 0 },
        payload: {
          kind: "mission_start",
          observed_at: "2025-01-01T00:00:01Z",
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
      mockLogger.debug.mockClear();

      const frame: StatusFrame = {
        type: "status",
        schema_version: "1.0.0",
        seq: 10,
        snapshot_seq: null,
        observed_at: null,
        source_epoch: { dcs_bios: 1, vaicom: 0, dcs_lua: 0 },
        payload: { kind: "source_connected", source: "dcs_bios" },
      };

      asTestClient().handleFrame(frame);

      expect(mockLogger.debug).toHaveBeenCalledWith(
        expect.stringContaining("source_connected"),
      );
    });
  });

  describe("SSE parsing integration", () => {
    it("updates lastSeq from SSE id field", () => {
      const frame: TelemetryFrame = {
        type: "telemetry",
        schema_version: "1.0.0",
        seq: 42,
        snapshot_seq: null,
        observed_at: null,
        source_epoch: { dcs_bios: 1, vaicom: 0, dcs_lua: 0 },
        payload: {
          ...defaultPayload(),
        },
      };

      asTestClient().processRawEvent(
        `id: 42\nevent: telemetry\ndata: ${JSON.stringify(frame)}`,
      );

      expect(client.getLastSeq()).toBe(42);
    });

    it("handles malformed JSON data gracefully", () => {
      mockLogger.error.mockClear();

      asTestClient().processRawEvent("id: 1\ndata: {invalid json}");

      expect(mockLogger.error).toHaveBeenCalled();
    });

    it("invokes frame callback on every parsed frame", () => {
      const frames: StreamFrame[] = [];
      client.onFrame((f) => frames.push(f));

      const frame: TelemetryFrame = {
        type: "telemetry",
        schema_version: "1.0.0",
        seq: 1,
        snapshot_seq: null,
        observed_at: null,
        source_epoch: { dcs_bios: 1, vaicom: 0, dcs_lua: 0 },
        payload: {
          ...defaultPayload(),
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
        schema_version: "1.0.0",
        seq: 1,
        snapshot_seq: null,
        observed_at: null,
        source_epoch: { dcs_bios: 1, vaicom: 0, dcs_lua: 0 },
        payload: {
          ...defaultPayload(),
        },
      };
      const frame2: TelemetryFrame = {
        type: "telemetry",
        schema_version: "1.0.0",
        seq: 2,
        snapshot_seq: null,
        observed_at: null,
        source_epoch: { dcs_bios: 2, vaicom: 0, dcs_lua: 0 },
        payload: {
          ...defaultPayload(),
        },
      };

      const raw =
        `id: 1\nevent: telemetry\ndata: ${JSON.stringify(frame1)}\n\n` +
        `id: 2\nevent: telemetry\ndata: ${JSON.stringify(frame2)}\n\n`;

      asTestClient().drainBuffer(raw);

      expect(frames).toHaveLength(2);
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
      expect(asTestClient().backoff.active).toBe(false);
    });
  });
});

describe("CoreStateClient fatal error classification", () => {
  type MockResponse = {
    statusCode: number;
    setEncoding: ReturnType<typeof vi.fn>;
    destroy: ReturnType<typeof vi.fn>;
    on: ReturnType<typeof vi.fn>;
    handlers: Record<string, (...args: unknown[]) => void>;
  };

  type MockRequest = {
    setTimeout: ReturnType<typeof vi.fn>;
    destroy: ReturnType<typeof vi.fn>;
    on: ReturnType<typeof vi.fn>;
    removeAllListeners: ReturnType<typeof vi.fn>;
    handlers: Record<string, (...args: unknown[]) => void>;
  };

  function createMockReq(): MockRequest {
    const req: MockRequest = {
      setTimeout: vi.fn(),
      destroy: vi.fn(),
      handlers: {},
      on: vi.fn(),
      removeAllListeners: vi.fn(),
    };
    req.on = vi.fn((event: string, cb: (...args: unknown[]) => void) => {
      req.handlers[event] = cb;
      return req as unknown as http.ClientRequest;
    });
    req.removeAllListeners = vi.fn(() => {
      for (const k of Object.keys(req.handlers)) delete req.handlers[k];
      return req as unknown as http.ClientRequest;
    });
    return req;
  }

  function createMockRes(statusCode: number): MockResponse {
    const res: MockResponse = {
      statusCode,
      setEncoding: vi.fn(),
      destroy: vi.fn(),
      handlers: {},
      on: vi.fn(),
    };
    res.on = vi.fn((event: string, cb: (...args: unknown[]) => void) => {
      res.handlers[event] = cb;
      return res as unknown as http.IncomingMessage;
    });
    return res;
  }

  interface HttpHarness {
    client: CoreStateClient;
    connectionCb: ReturnType<typeof vi.fn>;
    getCurrentReq(): MockRequest;
    fireResponse(statusCode: number): MockResponse;
    getSnapshotReq(): MockRequest;
    fireSnapshotResponse(): MockResponse;
  }

  function installHttpHarness(opts?: { token?: string | null }): HttpHarness {
    let currentReq: MockRequest | null = null;
    let currentCallback: ((res: http.IncomingMessage) => void) | null = null;
    let snapshotReq: MockRequest | null = null;
    let snapshotCallback: ((res: http.IncomingMessage) => void) | null = null;

    const mockGet = vi.mocked(http.get);
    mockGet.mockImplementation(((
      _url: unknown,
      optsOrCb: unknown,
      maybeCb?: unknown,
    ): http.ClientRequest => {
      const cb =
        typeof optsOrCb === "function"
          ? (optsOrCb as (res: http.IncomingMessage) => void)
          : (maybeCb as (res: http.IncomingMessage) => void);
      if (String(_url).includes("/v1/state")) {
        snapshotReq = createMockReq();
        snapshotCallback = cb;
        return snapshotReq as unknown as http.ClientRequest;
      }
      currentReq = createMockReq();
      currentCallback = cb;
      return currentReq as unknown as http.ClientRequest;
    }) as unknown as typeof http.get);

    const token = opts?.token === undefined ? "test-token" : opts.token;
    const client = new CoreStateClient("http://localhost:7201", { token });
    const connectionCb = vi.fn<(connected: boolean) => void>();
    client.onConnectionChanged(connectionCb);

    return {
      client,
      connectionCb,
      getCurrentReq: () => {
        if (!currentReq) throw new Error("http.get not called yet");
        return currentReq;
      },
      fireResponse: (statusCode: number) => {
        if (!currentCallback) throw new Error("no pending http.get callback");
        const res = createMockRes(statusCode);
        currentCallback(res as unknown as http.IncomingMessage);
        return res;
      },
      getSnapshotReq: () => {
        if (!snapshotReq) throw new Error("no snapshot request");
        return snapshotReq;
      },
      fireSnapshotResponse: () => {
        if (!snapshotCallback) throw new Error("no snapshot callback");
        const res = createMockRes(200);
        snapshotCallback(res as unknown as http.IncomingMessage);
        return res;
      },
    };
  }

  type FatalTestableClient = {
    backoff: ReconnectBackoff;
    lastErrorFatal: boolean;
    lastError: string | null;
    connected: boolean;
    token: string | null;
    setConnected(v: boolean): void;
  };

  function asFatalClient(c: CoreStateClient): FatalTestableClient {
    return c as unknown as FatalTestableClient;
  }

  // Flush pending microtasks so any trailing side-effects queued via
  // Promise.then / queueMicrotask have a chance to fire before we assert.
  // Uses microtask-only flushing (Promise.resolve) so it works in both
  // real and fake-timer modes — setImmediate is stubbed under fake timers.
  async function flushAsync(): Promise<void> {
    await Promise.resolve();
    await Promise.resolve();
  }

  beforeEach(() => {
    vi.mocked(reloadIpcToken).mockReturnValue("test-token");
    vi.mocked(http.get).mockReset();
    mockLogger.error.mockClear();
    mockLogger.warn.mockClear();
    mockLogger.info.mockClear();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  describe("source lifecycle synchronization", () => {
    function snapshot(h: HttpHarness, state: UnifiedState): void {
      const response = h.fireSnapshotResponse();
      response.handlers.data?.(JSON.stringify(state));
      response.handlers.end?.();
    }
    function send(stream: MockResponse, frame: StreamFrame): void {
      stream.handlers.data?.(
        `id: ${frame.seq}\ndata: ${JSON.stringify(frame)}\n\n`,
      );
    }
    function lifecycle(
      seq: number,
      revision: number | null,
      kind: StatusFrame["payload"]["kind"] = "source_connected",
      epoch = 1,
    ): StatusFrame {
      return {
        type: "status",
        schema_version: "1.0.0",
        seq,
        snapshot_seq: revision,
        observed_at: null,
        source_epoch: { dcs_bios: epoch, vaicom: 0, dcs_lua: 0 },
        payload: { kind, source: "dcs_bios", message: "not a health contract" },
      };
    }
    function current(revision: number, epoch = 1): UnifiedState {
      const state = qualifiedState();
      state.revision = revision;
      state.status.dcs_bios.epoch = epoch;
      return state;
    }
    const fetchCount = () =>
      vi
        .mocked(http.get)
        .mock.calls.filter(([url]) => String(url).includes("/v1/state")).length;
    const prompt = (h: HttpHarness) =>
      buildStateContextPrompt(h.client.getState());

    it.each([
      [11, 251],
      [10, 250],
    ] as const)("reconciles comms revision %i against the accepted snapshot", (commsRevision, expectedFrequency) => {
      const h = installHttpHarness();
      const binding = {
        core_instance_id: "core",
        generation: 1,
        mission_id: "mission",
        player_revision: 1,
      };
      const context: ContextSnapshot = {
        version: 1,
        context_protocol: 1,
        binding,
        lifecycle: {
          ...binding,
          status: "active",
          producer_epoch: "epoch",
          reason: "confirmed",
          reference_revision: 1,
        },
        observation_id: "core:1",
        aircraft: null,
        sources: [],
        reference_revision: 1,
      };
      const baseline = current(10);
      baseline.context = context;
      baseline.lua = { altitude_ft: 100 };
      baseline.comms = {
        mission: { theatre: "Caucasus" },
        player: {},
        radios: [{ name: "UHF", frequency_mhz: 250 }],
        recipients: {},
      };
      const updates: string[] = [];
      h.client.onStateChanged((state) =>
        updates.push(
          `${state.lua.altitude_ft}:${state.comms?.radios[0]?.frequency_mhz}`,
        ),
      );
      h.client.connect();
      const stream = h.fireResponse(200);
      send(stream, {
        ...lifecycle(1, 11),
        type: "telemetry",
        binding,
        payload: { ...defaultPayload(), lua: { altitude_ft: 200 } },
      });
      send(stream, {
        ...lifecycle(2, commsRevision),
        type: "state",
        binding,
        payload: {
          kind: "comms",
          comms: {
            mission: { theatre: "Caucasus" },
            player: {},
            radios: [{ name: "UHF", frequency_mhz: 251 }],
            recipients: {},
          },
        },
      });
      snapshot(h, baseline);
      expect(updates).toContain("200:250");
      expect(updates).toContain(`200:${expectedFrequency}`);
      if (commsRevision === 11)
        expect(updates.indexOf("200:250")).toBeLessThan(
          updates.indexOf("200:251"),
        );
      expect(h.client.getState().lua.altitude_ft).toBe(200);
      expect(h.client.getState().comms?.radios[0]?.frequency_mhz).toBe(
        expectedFrequency,
      );
      expect(h.client.isSynchronized()).toBe(true);
      expect(fetchCount()).toBe(1);
      h.client.disconnect();
    });

    it("retains later lanes and events when a drain callback starts a replacement snapshot", () => {
      const h = installHttpHarness();
      const binding = {
        core_instance_id: "core",
        generation: 1,
        mission_id: "mission",
        player_revision: 1,
      };
      const context: ContextSnapshot = {
        version: 1,
        context_protocol: 1,
        binding,
        lifecycle: {
          ...binding,
          status: "active",
          producer_epoch: "epoch",
          reason: "confirmed",
          reference_revision: 1,
        },
        observation_id: "core:1",
        aircraft: null,
        sources: [],
        reference_revision: 1,
      };
      const baseline = current(10);
      baseline.context = context;
      baseline.lua = { altitude_ft: 100 };
      baseline.comms = {
        mission: { theatre: "Caucasus" },
        player: {},
        radios: [{ name: "UHF", frequency_mhz: 250 }],
        recipients: {},
      };
      const delivery: string[] = [];
      let replacementStarted = false;
      h.client.onStateChanged((state) => {
        if (state.lua.altitude_ft === 200 && !replacementStarted) {
          replacementStarted = true;
          delivery.push(`telemetry:${h.client.getLastSeq()}`);
          void (
            h.client as unknown as { fetchFullState(): Promise<void> }
          ).fetchFullState();
        }
        if (state.comms?.radios[0]?.frequency_mhz === 251)
          delivery.push(`comms:${h.client.getLastSeq()}`);
      });
      h.client.onEventReceived(() =>
        delivery.push(`event:${h.client.getLastSeq()}`),
      );
      h.client.connect();
      const stream = h.fireResponse(200);
      send(stream, {
        ...lifecycle(1, 11),
        type: "telemetry",
        binding,
        payload: { ...defaultPayload(), lua: { altitude_ft: 200 } },
      });
      send(stream, {
        ...lifecycle(2, 11),
        type: "state",
        binding,
        payload: {
          kind: "comms",
          comms: {
            mission: { theatre: "Caucasus" },
            player: {},
            radios: [{ name: "UHF", frequency_mhz: 251 }],
            recipients: {},
          },
        },
      });
      send(stream, {
        ...lifecycle(3, 11),
        type: "event",
        binding,
        payload: { kind: "test_event" },
      });
      snapshot(h, baseline);
      expect(delivery).toEqual(["telemetry:null"]);
      expect(h.client.getLastSeq()).toBe(1);
      expect(h.client.getState().comms?.radios[0]?.frequency_mhz).toBe(250);
      expect(h.client.isSynchronized()).toBe(false);
      expect(fetchCount()).toBe(2);
      snapshot(h, baseline);
      expect(delivery).toEqual([
        "telemetry:null",
        "comms:1",
        "event:2",
        "comms:3",
      ]);
      expect(h.client.getLastSeq()).toBe(3);
      expect(h.client.isSynchronized()).toBe(true);
      expect(fetchCount()).toBe(2);
      h.client.disconnect();
    });

    it("rejects delayed HTTP baselines before an observed same-Binding reference barrier", () => {
      const h = installHttpHarness();
      const binding = {
        core_instance_id: "core",
        generation: 1,
        mission_id: "mission",
        player_revision: 1,
      };
      const context = (reference: number): ContextSnapshot => ({
        version: 1,
        context_protocol: 1,
        binding,
        lifecycle: {
          ...binding,
          status: "active",
          producer_epoch: "epoch",
          reason: "confirmed",
          reference_revision: reference,
        },
        observation_id: `core:${reference}`,
        aircraft: null,
        sources: [],
        reference_revision: reference,
      });
      const old = current(10);
      old.context = context(1);
      h.client.connect();
      const stream = h.fireResponse(200);
      send(stream, {
        ...lifecycle(1, 11),
        type: "event",
        binding,
        payload: {
          kind: "context_event",
          version: 1,
          core_instance_id: "core",
          event_sequence: 1,
          event: { kind: "snapshot", snapshot: context(2) },
        },
      });
      expect(h.client.getState().context?.reference_revision).toBe(2);
      snapshot(h, old);
      expect(h.client.getState().context?.reference_revision).toBe(2);
      expect(h.client.getState().revision).toBe(11);
      expect(h.client.isSynchronized()).toBe(false);
      expect(fetchCount()).toBe(2);
      const fresh = current(11);
      fresh.context = context(2);
      snapshot(h, fresh);
      expect(h.client.isSynchronized()).toBe(true);
      expect(h.client.getState().context?.reference_revision).toBe(2);
      h.client.disconnect();
    });

    it.each([
      10,
      11,
      null,
    ])("rejects a delayed first navigation result after withdrawal at revision %s and an older baseline", async (withdrawalRevision) => {
      const h = installHttpHarness();
      const binding = {
        core_instance_id: "core",
        generation: 1,
        mission_id: "mission",
        player_revision: 1,
      };
      const context: ContextSnapshot = {
        version: 1,
        context_protocol: 1,
        binding,
        lifecycle: {
          ...binding,
          status: "active",
          producer_epoch: "epoch",
          reason: "confirmed",
          reference_revision: 1,
        },
        observation_id: "core:1",
        aircraft: null,
        sources: [
          { source_id: "ownship_route", connected: true, stale: false },
        ],
        reference_revision: 1,
      };
      const baseline = { ...current(10), context };
      h.client.connect();
      const stream = h.fireResponse(200);
      snapshot(h, baseline);
      let complete!: (result: QueryResult) => void;
      const turn = new ReadOnlyTurn(context, {
        query: () =>
          new Promise<QueryResult>((resolve) => {
            complete = resolve;
          }),
      });
      const pending = turn.query(
        "navigation",
        { kind: "navigation", select: "references", reference_ids: [] },
        () => h.client.isSynchronized(),
        undefined,
        (result) =>
          qualifyNavigationResult(
            result,
            context,
            h.client.getState().context ?? null,
            { kind: "navigation", select: "references", reference_ids: [] },
          ),
      );
      await Promise.resolve();
      send(stream, lifecycle(1, 10, "resync_required"));
      const withdrawn: ContextSnapshot = {
        ...context,
        observation_id: "core:2",
        sources: [
          { source_id: "ownship_route", connected: false, stale: true },
        ],
      };
      send(stream, {
        ...lifecycle(2, withdrawalRevision),
        type: "event",
        binding,
        payload: {
          kind: "context_event",
          version: 1,
          core_instance_id: "core",
          event_sequence: 1,
          event: { kind: "snapshot", snapshot: withdrawn },
        },
      });
      expect(h.client.getState().context?.sources[0].connected).toBe(false);
      snapshot(h, baseline);
      // A replacement request covers the withdrawal's receipt, including
      // wall-clock health changes without newer revision metadata.
      if (!h.client.isSynchronized())
        snapshot(h, { ...current(11), context: withdrawn });
      expect(h.client.isSynchronized()).toBe(true);
      complete({
        version: 1,
        call_id: "navigation",
        binding,
        observation_id: "core:1",
        status: "ok",
        error: null,
        data: {
          kind: "navigation",
          ownship: null,
          geometry: [],
          references: [
            {
              id: "route:1",
              label: "WAY PT 1",
              kind: "waypoint",
              meaning: "planned_location",
              provenance: "ownship_route",
              reference_revision: 1,
              position: {
                latitude_deg: 36,
                longitude_deg: -115,
                altitude_m: null,
              },
            },
          ],
        },
        limitations: [],
        omitted_count: 0,
        next_cursor: null,
      });
      const first = await pending;
      expect(first?.status).toBe("unavailable");
      expect(first?.data).toBeNull();
      expect(fetchCount()).toBe(3);
      expect(h.client.getState().context?.sources[0].connected).toBe(false);
      turn.cancel();
      h.client.disconnect();
    });

    it("synchronizes while same-reference context and telemetry progress precede every HTTP response", () => {
      const h = installHttpHarness();
      const binding = {
        core_instance_id: "core",
        generation: 1,
        mission_id: "mission",
        player_revision: 1,
      };
      const context: ContextSnapshot = {
        version: 1,
        context_protocol: 1,
        binding,
        lifecycle: {
          ...binding,
          status: "active",
          producer_epoch: "epoch",
          reason: "confirmed",
          reference_revision: 1,
        },
        observation_id: "core:1",
        aircraft: null,
        sources: [],
        reference_revision: 1,
      };
      const state = (revision: number) => ({
        ...current(revision),
        context,
        lua: { altitude_ft: revision },
      });
      h.client.connect();
      const stream = h.fireResponse(200);
      snapshot(h, state(9));
      send(stream, lifecycle(1, 10, "resync_required"));
      let revision = 10;
      let seq = 1;
      for (
        let attempt = 0;
        attempt < 4 && !h.client.isSynchronized();
        attempt++
      ) {
        const captured = state(revision);
        revision++;
        send(stream, {
          ...lifecycle(++seq, revision),
          type: "event",
          binding,
          payload: {
            kind: "context_event",
            version: 1,
            core_instance_id: "core",
            event_sequence: attempt + 1,
            event: { kind: "snapshot", snapshot: context },
          },
        });
        send(stream, {
          ...lifecycle(++seq, revision),
          type: "telemetry",
          binding,
          payload: { ...defaultPayload(), lua: { altitude_ft: revision } },
        });
        snapshot(h, captured);
      }
      expect(h.client.isSynchronized()).toBe(true);
      expect(fetchCount()).toBe(2);
      expect(h.client.getState().revision).toBe(11);
      expect(h.client.getState().lua.altitude_ft).toBe(11);
      expect(h.client.getState().context?.reference_revision).toBe(1);
      h.client.disconnect();
    });

    it("synchronizes over HTTP/SSE while ordinary progress continues before every response", async () => {
      const actualHttp =
        await vi.importActual<typeof import("node:http")>("node:http");
      vi.mocked(http.get).mockImplementation(actualHttp.get);
      let stream: http.ServerResponse | undefined;
      let seq = 0;
      let revision = 1;
      let epoch = 1;
      let snapshots = 0;
      let pending:
        | { response: http.ServerResponse; body: string; sequence: number }
        | undefined;
      const progress = () => {
        if (!stream) return;
        revision++;
        epoch++;
        const frames: StreamFrame[] = [
          lifecycle(++seq, revision, "source_epoch_changed", epoch),
          {
            ...lifecycle(++seq, revision, "source_epoch_changed", epoch),
            type: "telemetry",
            payload: {
              ...defaultPayload(),
              gauges: current(revision, epoch).gauges,
            },
          },
          {
            ...lifecycle(++seq, revision, "source_epoch_changed", epoch),
            type: "event",
            payload: { kind: "test_event" },
          },
        ];
        for (const frame of frames)
          stream.write(`id: ${frame.seq}\ndata: ${JSON.stringify(frame)}\n\n`);
      };
      const server = actualHttp.createServer((req, res) => {
        if (req.url === "/v1/stream") {
          stream = res;
          res.writeHead(200, { "Content-Type": "text/event-stream" });
          const connected = lifecycle(
            ++seq,
            revision,
            "source_connected",
            epoch,
          );
          res.write(
            `id: ${connected.seq}\ndata: ${JSON.stringify(connected)}\n\n`,
          );
        } else if (req.url === "/v1/state") {
          snapshots++;
          const body = JSON.stringify(current(revision, epoch));
          // Capture the snapshot, then force a new epoch through the actual
          // client's frame callback before releasing this HTTP response.
          progress();
          pending = { response: res, body, sequence: seq };
        } else res.writeHead(404).end();
      });
      await new Promise<void>((resolve) =>
        server.listen(0, "127.0.0.1", resolve),
      );
      const address = server.address();
      if (!address || typeof address === "string")
        throw new Error("No test port");
      const client = new CoreStateClient(`http://127.0.0.1:${address.port}`, {
        token: "test-token",
      });
      let delivered = 0;
      let progressTimer: ReturnType<typeof setInterval> | undefined;
      client.onEventReceived(() => delivered++);
      client.onFrame((frame) => {
        if (pending && frame.seq >= pending.sequence) {
          const response = pending;
          pending = undefined;
          response.response.writeHead(200, {
            "Content-Type": "application/json",
          });
          response.response.end(response.body);
        }
      });
      try {
        client.connect();
        progressTimer = setInterval(progress, 2);
        await expect
          .poll(() => client.isSynchronized(), { timeout: 2000 })
          .toBe(true);
        expect(snapshots).toBe(1);
        expect(buildStateContextPrompt(client.getState())).toContain(
          "10000 lb",
        );
        await expect
          .poll(() => delivered, { timeout: 2000 })
          .toBeGreaterThan(20);
        expect(client.isSynchronized()).toBe(true);
        expect(snapshots).toBe(1);
        expect(client.getLastSeq()).toBeGreaterThan(60);
      } finally {
        clearInterval(progressTimer);
        client.disconnect();
        server.closeAllConnections();
        await new Promise<void>((resolve) => server.close(() => resolve()));
      }
    });

    it("completes each health sync despite epoch progress before every response", () => {
      const h = installHttpHarness();
      h.client.connect();
      const stream = h.fireResponse(200);
      snapshot(h, CoreStateClient.defaultState());
      const received = vi.fn();
      const frames = vi.fn();
      h.client.onEventReceived(received);
      h.client.onFrame(frames);
      let seq = 0;
      let revision = 1;
      let epoch = 1;
      const progress = () => {
        revision++;
        epoch++;
        send(stream, lifecycle(++seq, revision, "source_epoch_changed", epoch));
        send(stream, {
          ...lifecycle(++seq, revision, "source_epoch_changed", epoch),
          type: "telemetry",
          payload: {
            ...defaultPayload(),
            gauges: current(revision, epoch).gauges,
          },
        });
      };
      send(stream, lifecycle(++seq, revision, "source_connected", epoch));
      // Every response is captured before another ordinary update. A client
      // that waits for epoch silence will request again on every iteration.
      for (
        let attempt = 0;
        attempt < 4 && !h.client.isSynchronized();
        attempt++
      ) {
        const captured = current(revision, epoch);
        progress();
        snapshot(h, captured);
      }
      expect(h.client.isSynchronized()).toBe(true);
      expect(fetchCount()).toBe(2);
      expect(prompt(h)).toContain("10000 lb (cockpit indication)");
      expect(h.client.getLastSeq()).toBe(seq);
      const request = h.getCurrentReq();
      for (let update = 0; update < 600; update++) {
        progress();
        expect(h.client.isSynchronized()).toBe(true);
        expect(prompt(h)).toContain("10000 lb");
      }
      expect(fetchCount()).toBe(2);
      expect(request.destroy).not.toHaveBeenCalled();
      expect(h.client.getLastSeq()).toBe(seq);
      expect(frames).toHaveBeenCalledTimes(seq);

      send(stream, lifecycle(++seq, revision, "source_stale", epoch));
      expect(h.client.isSynchronized()).toBe(false);
      expect(prompt(h)).not.toContain("10000 lb");
      const stale = current(revision, epoch);
      stale.status.dcs_bios.stale = true;
      snapshot(h, stale);
      expect(prompt(h)).not.toContain("10000 lb");
      revision++;
      epoch++;
      send(stream, lifecycle(++seq, revision, "source_connected", epoch));
      const recovered = current(revision, epoch);
      progress();
      send(stream, {
        ...lifecycle(++seq, revision, "source_epoch_changed", epoch),
        type: "event",
        payload: { kind: "test_event" },
      });
      expect(received).not.toHaveBeenCalled();
      snapshot(h, recovered);
      expect(h.client.isSynchronized()).toBe(true);
      expect(prompt(h)).toContain("10000 lb");
      expect(fetchCount()).toBe(4);
      expect(received).toHaveBeenCalledTimes(1);
      expect(h.client.getLastSeq()).toBe(seq);
      h.client.disconnect();
    });

    it("recovers from a disconnected snapshot through lifecycle and telemetry frames", () => {
      const h = installHttpHarness();
      h.client.connect();
      const stream = h.fireResponse(200);
      snapshot(h, CoreStateClient.defaultState());
      send(stream, lifecycle(1, 2));
      send(stream, {
        ...lifecycle(2, 2),
        type: "telemetry",
        payload: { ...defaultPayload(), gauges: current(2).gauges },
      });
      expect(fetchCount()).toBe(2);
      expect(prompt(h)).not.toContain("10000 lb");
      snapshot(h, current(2));
      expect(h.client.isSynchronized()).toBe(true);
      expect(prompt(h)).toContain("10000 lb (cockpit indication)");
      expect(h.client.getLastSeq()).toBe(2);
      h.client.disconnect();
    });
    it("withholds authority immediately and drains covered concurrent transitions once", () => {
      const h = installHttpHarness();
      h.client.connect();
      const stream = h.fireResponse(200);
      snapshot(h, current(1));
      const observed: string[] = [];
      h.client.onStateChanged((state) =>
        observed.push(buildStateContextPrompt(state)),
      );
      const framePrompts: string[] = [];
      h.client.onFrame(() => framePrompts.push(prompt(h)));
      send(stream, lifecycle(1, 2, "source_stale"));
      expect(framePrompts[0]).not.toContain("10000 lb");
      expect(h.client.isSynchronized()).toBe(false);
      expect(prompt(h)).not.toContain("10000 lb");
      expect(observed.at(-1)).not.toContain("10000 lb");
      send(stream, lifecycle(2, 3, "source_epoch_changed", 2));
      send(stream, lifecycle(3, 3, "source_connected", 2));
      expect(fetchCount()).toBe(2);
      snapshot(h, current(3, 2));
      expect(fetchCount()).toBe(2);
      expect(h.client.isSynchronized()).toBe(true);
      expect(prompt(h)).toContain("10000 lb");
      expect(h.client.getLastSeq()).toBe(3);
      h.client.disconnect();
    });
    it("reconciles later buffered transitions before restoring authority or delivering subsequent events", () => {
      const h = installHttpHarness();
      const received = vi.fn();
      h.client.onEventReceived(received);
      h.client.connect();
      const stream = h.fireResponse(200);
      snapshot(h, current(1));
      send(stream, lifecycle(1, 2, "source_stale"));
      send(stream, lifecycle(2, 3, "source_connected", 2));
      send(stream, {
        ...lifecycle(3, 3, "source_connected", 2),
        type: "event",
        payload: { kind: "test_event" },
      });
      const stale = current(2);
      stale.status.dcs_bios.stale = true;
      snapshot(h, stale);
      expect(fetchCount()).toBe(3);
      expect(h.client.isSynchronized()).toBe(false);
      expect(prompt(h)).not.toContain("10000 lb");
      expect(received).not.toHaveBeenCalled();
      // The retained queue is acknowledged only after the later barrier.
      expect(h.client.getLastSeq()).toBe(1);
      snapshot(h, current(3, 2));
      expect(fetchCount()).toBe(3);
      expect(received).toHaveBeenCalledTimes(1);
      expect(h.client.getLastSeq()).toBe(3);
      expect(h.client.isSynchronized()).toBe(true);
      expect(prompt(h)).toContain("10000 lb");
      h.client.disconnect();
    });
    it("converges for optional revision metadata and preserves explicit resync event delivery", () => {
      const h = installHttpHarness();
      const received = vi.fn();
      const frames = vi.fn();
      h.client.onEventReceived(received);
      h.client.onFrame(frames);
      h.client.connect();
      const stream = h.fireResponse(200);
      snapshot(h, current(1));
      send(stream, lifecycle(1, null));
      send(stream, {
        ...lifecycle(2, 3, "source_connected", 2),
        type: "telemetry",
        payload: { ...defaultPayload(), gauges: current(2, 2).gauges },
      });
      send(stream, lifecycle(3, null, "source_connected", 2));
      const observed: string[] = [];
      h.client.onStateChanged((state) =>
        observed.push(buildStateContextPrompt(state)),
      );
      snapshot(h, current(2, 2));
      expect(h.client.isSynchronized()).toBe(false);
      expect(observed.every((value) => !value.includes("10000 lb"))).toBe(true);
      snapshot(h, current(3, 2));
      expect(fetchCount()).toBe(3);
      expect(h.client.isSynchronized()).toBe(true);
      send(stream, lifecycle(4, null, "resync_required", 2));
      send(stream, {
        ...lifecycle(5, null, "source_connected", 2),
        type: "event",
        payload: { kind: "test_event" },
      });
      expect(prompt(h)).not.toContain("10000 lb");
      expect(received).not.toHaveBeenCalled();
      snapshot(h, current(3, 2));
      expect(fetchCount()).toBe(4);
      expect(received).toHaveBeenCalledTimes(1);
      expect(frames).toHaveBeenCalledTimes(5);
      expect(h.client.getLastSeq()).toBe(5);
      expect(prompt(h)).toContain("10000 lb");
      h.client.disconnect();
    });

    it.each([
      "vaicom_state",
      "vaicom_events",
    ] as const)("reconciles covered and later %s health transitions", (source) => {
      const h = installHttpHarness();
      h.client.connect();
      const stream = h.fireResponse(200);
      const other =
        source === "vaicom_state" ? "vaicom_events" : "vaicom_state";
      const initial = current(10);
      initial.status[source] = { connected: true, stale: false, epoch: 1 };
      initial.status[other] = { connected: true, stale: false, epoch: 10 };
      snapshot(h, initial);
      const syncing = lifecycle(1, 11, "source_connected", 2);
      syncing.source_epoch.vaicom = 10;
      send(stream, syncing);
      const transition = lifecycle(2, 12, "source_stale", 2);
      transition.payload.source = source;
      transition.source_epoch.vaicom = 10;
      send(stream, transition);
      const fresh = current(12, 2);
      fresh.status[source] = { connected: true, stale: true, epoch: 2 };
      fresh.status[other] = { connected: true, stale: false, epoch: 10 };
      snapshot(h, fresh);
      expect(fetchCount()).toBe(2);
      expect(h.client.isSynchronized()).toBe(true);
      expect(h.client.getState().status[source].epoch).toBe(2);
      expect(h.client.getLastSeq()).toBe(2);
      expect(prompt(h)).toContain("10000 lb");
      const laterSync = lifecycle(3, 13, "source_connected", 3);
      laterSync.source_epoch.vaicom = 10;
      send(stream, laterSync);
      send(stream, {
        ...transition,
        payload: { ...transition.payload, kind: "source_connected" },
        seq: 4,
        snapshot_seq: 14,
        source_epoch: { dcs_bios: 3, vaicom: 10, dcs_lua: 0 },
      });
      const beforeLater = structuredClone(fresh);
      beforeLater.revision = 13;
      beforeLater.status.dcs_bios.epoch = 3;
      snapshot(h, beforeLater);
      expect(fetchCount()).toBe(4);
      expect(h.client.isSynchronized()).toBe(false);
      const afterLater = structuredClone(beforeLater);
      afterLater.revision = 14;
      afterLater.status[source] = { connected: true, stale: false, epoch: 3 };
      snapshot(h, afterLater);
      expect(fetchCount()).toBe(4);
      expect(h.client.isSynchronized()).toBe(true);
      expect(h.client.getLastSeq()).toBe(4);
      expect(h.client.getState().status[source].epoch).toBe(3);
      h.client.disconnect();
    });

    it("withholds publication across a buffered resync barrier after newer telemetry", () => {
      const h = installHttpHarness();
      const received = vi.fn();
      h.client.onEventReceived(received);
      h.client.connect();
      const stream = h.fireResponse(200);
      snapshot(h, current(1));
      send(stream, lifecycle(1, 2, "source_connected", 2));
      send(stream, {
        ...lifecycle(2, 3, "source_connected", 2),
        type: "telemetry",
        payload: { ...defaultPayload(), gauges: current(3, 2).gauges },
      });
      send(stream, lifecycle(3, null, "resync_required", 2));
      send(stream, {
        ...lifecycle(4, 3, "source_connected", 2),
        type: "event",
        payload: { kind: "test_event" },
      });
      const observed: string[] = [];
      h.client.onStateChanged((state) =>
        observed.push(buildStateContextPrompt(state)),
      );
      snapshot(h, current(2, 2));
      expect(observed.every((value) => !value.includes("10000 lb"))).toBe(true);
      expect(h.client.isSynchronized()).toBe(false);
      expect(received).not.toHaveBeenCalled();
      snapshot(h, current(3, 2));
      expect(fetchCount()).toBe(3);
      expect(h.client.isSynchronized()).toBe(true);
      expect(received).toHaveBeenCalledTimes(1);
      expect(h.client.getLastSeq()).toBe(4);
      expect(prompt(h)).toContain("10000 lb");
      h.client.disconnect();
    });

    it("reconciles staleness arriving after a healthy snapshot was captured at the same revision", () => {
      const h = installHttpHarness();
      h.client.connect();
      const stream = h.fireResponse(200);
      snapshot(h, current(1));
      send(stream, lifecycle(1, 2, "source_connected", 2));
      const captured = h.fireSnapshotResponse();
      captured.handlers.data?.(JSON.stringify(current(2, 2)));
      send(stream, lifecycle(2, 2, "source_stale", 2));
      const observed: string[] = [];
      h.client.onStateChanged((state) =>
        observed.push(buildStateContextPrompt(state)),
      );
      captured.handlers.end?.();
      expect(h.client.isSynchronized()).toBe(false);
      expect(prompt(h)).not.toContain("10000 lb");
      expect(observed.every((value) => !value.includes("10000 lb"))).toBe(true);
      expect(fetchCount()).toBe(3);
      const stale = current(2, 2);
      stale.status.dcs_bios.stale = true;
      snapshot(h, stale);
      expect(h.client.isSynchronized()).toBe(true);
      expect(prompt(h)).not.toContain("10000 lb");
      expect(fetchCount()).toBe(3);
      expect(h.client.getLastSeq()).toBe(2);
      send(stream, lifecycle(3, 3, "source_connected", 2));
      snapshot(h, current(3, 2));
      expect(h.client.isSynchronized()).toBe(true);
      expect(prompt(h)).toContain("10000 lb");
      h.client.disconnect();
    });

    it("never publishes intermediate gauges before a later buffered lifecycle is reconciled", () => {
      const h = installHttpHarness();
      h.client.connect();
      const stream = h.fireResponse(200);
      snapshot(h, current(1));
      send(stream, lifecycle(1, 2, "source_connected", 2));
      send(stream, {
        ...lifecycle(2, 3, "source_connected", 2),
        type: "telemetry",
        payload: { ...defaultPayload(), gauges: current(3, 2).gauges },
      });
      send(stream, lifecycle(3, 4, "source_stale", 2));
      const observed: string[] = [];
      h.client.onStateChanged((state) =>
        observed.push(buildStateContextPrompt(state)),
      );
      snapshot(h, current(2, 2));
      expect(observed.every((value) => !value.includes("10000 lb"))).toBe(true);
      const stale = current(4, 2);
      stale.status.dcs_bios.stale = true;
      snapshot(h, stale);
      expect(h.client.isSynchronized()).toBe(true);
      expect(prompt(h)).not.toContain("10000 lb");
      h.client.disconnect();
    });

    it("does not mistake a telemetry-incremented revision for snapshot lifecycle coverage", () => {
      const h = installHttpHarness();
      h.client.connect();
      const stream = h.fireResponse(200);
      snapshot(h, current(1));
      send(stream, lifecycle(1, 2, "source_stale"));
      send(stream, {
        ...lifecycle(2, 3, "source_connected", 2),
        type: "telemetry",
        payload: defaultPayload(),
      });
      send(stream, lifecycle(3, 3, "source_connected", 2));
      snapshot(h, current(2));
      expect(fetchCount()).toBe(3);
      expect(h.client.isSynchronized()).toBe(false);
      snapshot(h, current(3, 2));
      expect(h.client.isSynchronized()).toBe(true);
      h.client.disconnect();
    });

    it.each([
      "invalid",
      "obsolete",
      "older revision",
    ])("withholds after an %s lifecycle snapshot and restores on reconnect", (failure) => {
      const h = installHttpHarness();
      h.client.connect();
      const stream = h.fireResponse(200);
      snapshot(h, current(1));
      send(stream, lifecycle(1, 2, "source_stale"));
      const old = h.fireSnapshotResponse();
      if (failure === "obsolete") {
        h.client.connect();
        h.fireResponse(200);
      }
      old.handlers.data?.(
        JSON.stringify(
          failure === "invalid"
            ? { revision: 999 }
            : current(failure === "older revision" ? 1 : 999),
        ),
      );
      old.handlers.end?.();
      expect(h.client.isSynchronized()).toBe(false);
      expect(prompt(h)).not.toContain("10000 lb");
      if (failure !== "obsolete") {
        h.client.connect();
        h.fireResponse(200);
      }
      snapshot(h, current(4, 2));
      expect(h.client.isSynchronized()).toBe(true);
      expect(h.client.getState().revision).toBe(4);
      expect(prompt(h)).toContain("10000 lb");
      h.client.disconnect();
    });
  });

  describe("snapshot failure recovery", () => {
    it.each([
      "snapshot",
      "stream",
    ])("replays buffered transient events after a failed %s without skipping their IDs", (failure) => {
      vi.useFakeTimers();
      const h = installHttpHarness();
      const received = vi.fn();
      h.client.onEventReceived(received);
      const event = (seq: number) =>
        `id: ${seq}\nevent: event\ndata: ${JSON.stringify({
          type: "event",
          seq,
          schema_version: "1.0.0",
          snapshot_seq: null,
          observed_at: null,
          source_epoch: { dcs_bios: 1, vaicom: 0, dcs_lua: 0 },
          payload: { kind: "test_event" },
        })}\n\n`;
      const completeSnapshot = () => {
        const response = h.fireSnapshotResponse();
        response.handlers.data?.(
          JSON.stringify(CoreStateClient.defaultState()),
        );
        response.handlers.end?.();
      };
      h.client.connect();
      const first = h.fireResponse(200);
      completeSnapshot();
      first.handlers.data?.(event(1));
      expect(h.client.getLastSeq()).toBe(1);
      first.handlers.end?.();
      vi.advanceTimersByTime(10_000);
      const buffering = h.fireResponse(200);
      const failedSnapshot = h.fireSnapshotResponse();
      buffering.handlers.data?.(event(2));
      expect(received).toHaveBeenCalledTimes(1);
      expect(h.client.getLastSeq()).toBe(1);
      if (failure === "snapshot")
        failedSnapshot.handlers.error?.(new Error("interrupted"));
      else buffering.handlers.end?.();
      vi.advanceTimersByTime(10_000);
      const streamCall = vi.mocked(http.get).mock.calls.at(-1);
      expect(streamCall?.[1]).toMatchObject({
        headers: { "Last-Event-ID": "1" },
      });
      const recovered = h.fireResponse(200);
      recovered.handlers.data?.(event(2));
      completeSnapshot();
      expect(received).toHaveBeenCalledTimes(2);
      expect(h.client.getRecentEvents().map((e) => e.frame.seq)).toEqual([
        1, 2,
      ]);
      expect(h.client.getLastSeq()).toBe(2);
      expect(h.client.isSynchronized()).toBe(true);
      h.client.disconnect();
    });

    it.each([
      "error",
      "aborted",
      "close",
      "request-close",
    ])("recovers from snapshot %s without a request error event", (event) => {
      vi.useFakeTimers();
      const h = installHttpHarness();
      h.client.connect();
      h.fireResponse(200);
      const stream = h.getCurrentReq();
      const snapshot = h.getSnapshotReq();
      const response = h.fireSnapshotResponse();
      response.handlers.data?.('{"revision":');
      if (event === "request-close") snapshot.handlers.close?.();
      else response.handlers[event]?.(new Error("response interrupted"));

      // destroy() is deliberately inert in this mock: no request error
      // is emitted to provide cleanup or trigger reconnect on our behalf.
      expect(stream.destroy).toHaveBeenCalled();
      expect(h.client.isSynchronized()).toBe(false);
      vi.advanceTimersByTime(10_000);
      h.fireResponse(200);
      expect(h.getSnapshotReq()).not.toBe(snapshot);
      const recovered = h.fireSnapshotResponse();
      recovered.handlers.data?.(
        JSON.stringify({ ...CoreStateClient.defaultState(), revision: 42 }),
      );
      recovered.handlers.end?.();
      recovered.handlers.close?.();
      expect(h.client.isSynchronized()).toBe(true);
      expect(h.client.getState().revision).toBe(42);

      // Old terminal events cannot tear down the recovered generation.
      response.handlers.error?.(new Error("late error"));
      response.handlers.close?.();
      snapshot.handlers.close?.();
      expect(h.getCurrentReq().destroy).not.toHaveBeenCalled();
      expect(h.client.isSynchronized()).toBe(true);
      h.client.disconnect();
    });

    it("ignores a snapshot completed after SSE disconnects before retry", () => {
      vi.useFakeTimers();
      const h = installHttpHarness();
      h.client.connect();
      const stream = h.fireResponse(200);
      const response = h.fireSnapshotResponse();
      stream.handlers.end?.();
      response.handlers.data?.(
        JSON.stringify({ ...CoreStateClient.defaultState(), revision: 999 }),
      );
      response.handlers.end?.();
      expect(h.client.getStatus().connected).toBe(false);
      expect(h.client.isSynchronized()).toBe(false);
      expect(h.client.getState().revision).not.toBe(999);
      h.client.disconnect();
    });

    it("replaces an unfinished snapshot when its SSE stream reconnects", () => {
      vi.useFakeTimers();
      const h = installHttpHarness();
      h.client.connect();
      const stream = h.fireResponse(200);
      const snapshot = h.getSnapshotReq();
      const oldResponse = h.fireSnapshotResponse();
      stream.handlers.end?.();
      vi.advanceTimersByTime(10_000);
      h.fireResponse(200);
      expect(snapshot.destroy).toHaveBeenCalled();
      expect(h.getSnapshotReq()).not.toBe(snapshot);
      const fresh = h.fireSnapshotResponse();
      oldResponse.handlers.data?.(
        JSON.stringify({ ...CoreStateClient.defaultState(), revision: 999 }),
      );
      oldResponse.handlers.end?.();
      oldResponse.handlers.error?.(new Error("stale snapshot"));
      expect(h.client.isSynchronized()).toBe(false);
      expect(h.getCurrentReq().destroy).not.toHaveBeenCalled();
      fresh.handlers.data?.(
        JSON.stringify({ ...CoreStateClient.defaultState(), revision: 2 }),
      );
      fresh.handlers.end?.();
      expect(h.client.isSynchronized()).toBe(true);
      expect(h.client.getState().revision).toBe(2);
      h.client.disconnect();
    });
  });

  describe("fatal branch (401/403)", () => {
    it("401 with unchanged token marks fatal, no reconnect, callback fires exactly once", async () => {
      const h = installHttpHarness();
      h.client.connect();
      h.fireResponse(401);
      await flushAsync();

      const internals = asFatalClient(h.client);
      const status = h.client.getStatus();

      expect(status.fatal).toBe(true);
      expect(status.error).toMatch(/401/);
      expect(status.connected).toBe(false);
      expect(internals.backoff.active).toBe(false);
      expect(hasPendingReconnectTimer(internals.backoff)).toBe(false);
      expect(h.connectionCb).toHaveBeenCalledTimes(1);
      expect(h.connectionCb).toHaveBeenCalledWith(false);

      // Re-assert after additional microtask flushing to catch any
      // stray double-fire from a trailing request-level error emit.
      await flushAsync();
      expect(h.connectionCb).toHaveBeenCalledTimes(1);
    });

    it("403 marks fatal", async () => {
      const h = installHttpHarness();
      h.client.connect();
      h.fireResponse(403);
      await flushAsync();

      expect(h.client.getStatus().fatal).toBe(true);
      expect(asFatalClient(h.client).backoff.active).toBe(false);
      expect(h.connectionCb).toHaveBeenCalledTimes(1);
    });

    it("firing request.on('error') after fatal does not double-fire callback or reschedule", async () => {
      const h = installHttpHarness();
      h.client.connect();
      h.fireResponse(401);
      await flushAsync();

      expect(h.connectionCb).toHaveBeenCalledTimes(1);

      // Simulate request-level error fired after markFatal's res.destroy().
      const req = h.getCurrentReq();
      req.handlers.error?.(new Error("ECONNRESET"));
      await flushAsync();

      const internals = asFatalClient(h.client);
      expect(h.connectionCb).toHaveBeenCalledTimes(1);
      expect(hasPendingReconnectTimer(internals.backoff)).toBe(false);
      expect(h.client.getStatus().fatal).toBe(true);
    });
  });

  describe("token rotation carve-out", () => {
    it("401 never replaces a caller-owned explicit token", async () => {
      const h = installHttpHarness({ token: "fixture-token" });
      vi.mocked(reloadIpcToken).mockClear();
      vi.mocked(reloadIpcToken).mockReturnValue("different-file-token");
      h.client.connect();
      h.fireResponse(401);
      await flushAsync();
      expect(reloadIpcToken).not.toHaveBeenCalled();
      expect(asFatalClient(h.client).token).toBe("fixture-token");
      expect(h.client.getStatus().fatal).toBe(true);
    });

    it("401 with rotated token reloads and schedules transient reconnect", async () => {
      vi.useFakeTimers();
      const h = installHttpHarness({ token: null });
      vi.mocked(reloadIpcToken).mockReturnValue("old-token");
      h.client.connect();
      vi.mocked(reloadIpcToken).mockReturnValue("new-token");
      h.fireResponse(401);
      await flushAsync();

      const internals = asFatalClient(h.client);
      expect(h.client.getStatus().fatal).toBe(false);
      expect(internals.backoff.active).toBe(true);
      expect(hasPendingReconnectTimer(internals.backoff)).toBe(true);
      expect(internals.token).toBe("new-token");
      expect(mockLogger.warn).toHaveBeenCalled();
    });
  });

  describe("classifier override: 400 is transient", () => {
    it("400 does NOT latch fatal (Core uses 400 for transient SSE registration failures)", async () => {
      vi.useFakeTimers();
      const h = installHttpHarness();
      h.client.connect();
      h.fireResponse(400);
      await flushAsync();

      const internals = asFatalClient(h.client);
      expect(h.client.getStatus().fatal).toBe(false);
      expect(internals.backoff.active).toBe(true);
      expect(hasPendingReconnectTimer(internals.backoff)).toBe(true);
    });
  });

  describe("transient branch", () => {
    it("500 schedules reconnect, no fatal", async () => {
      vi.useFakeTimers();
      const h = installHttpHarness();
      h.client.connect();
      h.fireResponse(500);
      await flushAsync();

      expect(h.client.getStatus().fatal).toBe(false);
      expect(hasPendingReconnectTimer(asFatalClient(h.client).backoff)).toBe(
        true,
      );
    });

    it("429 schedules reconnect, no fatal", async () => {
      vi.useFakeTimers();
      const h = installHttpHarness();
      h.client.connect();
      h.fireResponse(429);
      await flushAsync();

      expect(h.client.getStatus().fatal).toBe(false);
      expect(hasPendingReconnectTimer(asFatalClient(h.client).backoff)).toBe(
        true,
      );
    });
  });

  describe("established stream then fatal reconnect", () => {
    it("200 success → end → scheduled retry → 401 → fatal latch", async () => {
      vi.useFakeTimers();
      const h = installHttpHarness();
      h.client.connect();

      // First call: successful connect.
      const firstRes = h.fireResponse(200);
      await flushAsync();
      expect(h.client.getStatus().connected).toBe(true);
      expect(h.connectionCb).toHaveBeenCalledWith(true);

      // Stream ends gracefully.
      firstRes.handlers.end?.();
      expect(h.client.getStatus().connected).toBe(false);
      expect(hasPendingReconnectTimer(asFatalClient(h.client).backoff)).toBe(
        true,
      );

      // Advance fake timers to trigger the scheduleStreamRetry callback,
      // which re-calls startStream() → http.get (second invocation).
      vi.advanceTimersByTime(10_000);
      const mockedGet = vi.mocked(http.get);
      expect(mockedGet.mock.calls.length).toBeGreaterThanOrEqual(2);

      // Fire 401 on the new pending callback.
      h.fireResponse(401);
      await flushAsync();

      expect(h.client.getStatus().fatal).toBe(true);
      expect(asFatalClient(h.client).backoff.active).toBe(false);
      expect(hasPendingReconnectTimer(asFatalClient(h.client).backoff)).toBe(
        false,
      );
      // Expected callback sequence: (true) open, (false) end, (false) fatal.
      expect(h.connectionCb.mock.calls.length).toBe(3);
      expect(h.connectionCb.mock.calls.at(-1)?.[0]).toBe(false);
    });
  });

  describe("manual recovery", () => {
    it("connect() after fatal clears the latch and calls http.get again", async () => {
      const h = installHttpHarness();
      h.client.connect();
      h.fireResponse(401);
      await flushAsync();

      expect(h.client.getStatus().fatal).toBe(true);
      const mockedGet = vi.mocked(http.get);
      expect(mockedGet.mock.calls.length).toBe(1);

      h.client.connect();
      expect(h.client.getStatus().fatal).toBe(false);
      expect(mockedGet.mock.calls.length).toBe(2);
      expect(asFatalClient(h.client).backoff.active).toBe(true);
    });
  });

  describe("disconnect clears fatal state", () => {
    it("disconnect after fatal resets lastErrorFatal and lastError", async () => {
      const h = installHttpHarness();
      h.client.connect();
      h.fireResponse(401);
      await flushAsync();
      expect(h.client.getStatus().fatal).toBe(true);

      h.client.disconnect();
      expect(h.client.getStatus().fatal).toBe(false);
      expect(h.client.getStatus().error).toBeNull();
    });
  });

  describe("scheduleStreamRetry delay-doubling guard", () => {
    it("back-to-back transient errors produce a single delay step", async () => {
      vi.useFakeTimers();
      const h = installHttpHarness();
      h.client.connect();
      const res = h.fireResponse(200);
      await flushAsync();

      const delayBefore = asFatalClient(h.client).backoff.currentDelay;
      // Fire both end AND error on the same response: the site calls
      // scheduleStreamRetry from both handlers, and the backoff's
      // pending-timer dedup must cause the second call to no-op.
      res.handlers.end?.();
      res.handlers.error?.(new Error("network"));

      const delayAfter = asFatalClient(h.client).backoff.currentDelay;
      expect(delayAfter).toBe(Math.min(delayBefore * 1.5, 30_000));
      expect(hasPendingReconnectTimer(asFatalClient(h.client).backoff)).toBe(
        true,
      );
    });
  });

  describe("connect() teardown of prior lifecycle", () => {
    it("connect() called while reconnect timer is pending clears the timer and does not leak concurrent fires", async () => {
      vi.useFakeTimers();
      const h = installHttpHarness();

      // Arm a reconnect timer via a transient 500.
      h.client.connect();
      h.fireResponse(500);
      await flushAsync();
      expect(hasPendingReconnectTimer(asFatalClient(h.client).backoff)).toBe(
        true,
      );
      const mockedGet = vi.mocked(http.get);
      expect(mockedGet.mock.calls.length).toBe(1);

      // Re-enter connect() while the timer is still pending. The old timer
      // must be cleared so it can't fire a second startStream() later.
      h.client.connect();
      expect(mockedGet.mock.calls.length).toBe(2);

      // Advance well past the old delay. If the teardown worked, no
      // additional http.get() should fire from a stale timer.
      vi.advanceTimersByTime(60_000);
      expect(mockedGet.mock.calls.length).toBe(2);
    });

    it("connect() aborts an in-flight request before opening a new one", async () => {
      const h = installHttpHarness();
      h.client.connect();
      // Don't fire a response — simulate an in-flight handshake.
      const firstReq = h.getCurrentReq();
      expect(firstReq.destroy).not.toHaveBeenCalled();

      // Manual reconnect while the prior request is still open.
      h.client.connect();
      expect(firstReq.destroy).toHaveBeenCalled();
      // And a new http.get fired for the fresh attempt.
      expect(vi.mocked(http.get).mock.calls.length).toBe(2);
    });

    it("abortRequest() detaches real listeners and installs a swallow before destroy", async () => {
      const h = installHttpHarness();
      h.client.connect();
      const oldReq = h.getCurrentReq();
      const originalErrorHandler = oldReq.handlers.error;
      expect(originalErrorHandler).toBeDefined();
      expect(oldReq.removeAllListeners).not.toHaveBeenCalled();

      // Rapid reconnect — triggers abortRequest on oldReq.
      h.client.connect();

      // removeAllListeners was called to detach the original scheduleStreamRetry
      // handler, and abortRequest installed a no-op swallow listener before
      // destroy() to absorb node:http's post-destroy async 'error' emit
      // without crashing on an unhandled error event.
      expect(oldReq.removeAllListeners).toHaveBeenCalled();
      expect(oldReq.handlers.error).toBeDefined();
      expect(oldReq.handlers.error).not.toBe(originalErrorHandler);
      expect(oldReq.destroy).toHaveBeenCalled();
    });
  });

  describe("stale-lifecycle identity guards (F1-F4)", () => {
    // These tests simulate events from a prior lifecycle firing after a
    // new lifecycle has begun. The `req !== this.request` stale-guard in
    // every handler must short-circuit them so the new lifecycle's state
    // is not corrupted.

    it("F1: stale request.on('error') is blocked by the req-identity guard even if invoked manually", async () => {
      vi.useFakeTimers();
      const h = installHttpHarness();
      h.client.connect();
      h.fireResponse(500);
      await flushAsync();

      // Snapshot the error handler BEFORE the second connect() triggers
      // abortRequest → removeAllListeners. This captures the closure the
      // way node:http would keep a reference internally between the
      // destroy() call and the async 'error' emit.
      const oldReq = h.getCurrentReq();
      const staleErrorHandler = oldReq.handlers.error;
      expect(staleErrorHandler).toBeDefined();

      h.client.connect();
      const mockedGet = vi.mocked(http.get);
      const callsBefore = mockedGet.mock.calls.length;

      // Invoke the snapshotted handler — it closes over the OLD `req`
      // local, so the stale guard `req !== this.request` must short-circuit.
      staleErrorHandler?.(new Error("late abort"));
      await flushAsync();

      // No ghost reconnect timer armed, no additional http.get fires.
      vi.advanceTimersByTime(60_000);
      expect(mockedGet.mock.calls.length).toBe(callsBefore);
    });

    it("F2: stale res.on('error') from lifecycle A does not flip lifecycle B's connected state", async () => {
      vi.useFakeTimers();
      const h = installHttpHarness();
      h.client.connect();
      const resA = h.fireResponse(200);
      await flushAsync();
      expect(h.client.isConnected()).toBe(true);

      // Snapshot lifecycle-A's res error handler before lifecycle B begins.
      const staleResErrorHandler = resA.handlers.error;
      expect(staleResErrorHandler).toBeDefined();

      // Drive end → scheduled reconnect → lifecycle B opens with 200.
      resA.handlers.end?.();
      expect(h.client.isConnected()).toBe(false);
      vi.advanceTimersByTime(10_000);
      h.fireResponse(200);
      await flushAsync();
      expect(h.client.isConnected()).toBe(true);
      h.connectionCb.mockClear();

      // Fire the snapshotted lifecycle-A res.error handler. Its closure's
      // `req` is the OLD request, which is no longer === this.request, so
      // the guard short-circuits and lifecycle B's connected state stays
      // true with no spurious (false) callback.
      staleResErrorHandler?.(new Error("ECONNRESET"));
      await flushAsync();

      expect(h.client.isConnected()).toBe(true);
      expect(h.connectionCb).not.toHaveBeenCalled();
    });

    it("F3: post-disconnect buffered data does not fire onStateChanged", async () => {
      const h = installHttpHarness();
      const stateCb = vi.fn();
      h.client.onStateChanged(stateCb);
      h.client.connect();
      const res = h.fireResponse(200);
      await flushAsync();

      // Snapshot the data handler before disconnect detaches it.
      const staleDataHandler = res.handlers.data;
      expect(staleDataHandler).toBeDefined();

      h.client.disconnect();
      stateCb.mockClear();

      // Fire a telemetry frame on the stale data handler. The closure's
      // `req` is the aborted request, no longer === this.request (null),
      // so the guard must short-circuit before drainBuffer/handleFrame.
      const frame = {
        type: "telemetry",
        schema_version: "1.0.0",
        seq: 1,
        snapshot_seq: null,
        observed_at: null,
        source_epoch: { dcs_bios: 1, vaicom: 0, dcs_lua: 0 },
        payload: {
          bios: {},
          lua: {},
          derived: {
            power_state: "unknown",
            phase: "Startup",
            phase_confidence: 0,
          },
        },
      };
      staleDataHandler?.(
        `id: 1\nevent: telemetry\ndata: ${JSON.stringify(frame)}\n\n`,
      );
      await flushAsync();

      expect(stateCb).not.toHaveBeenCalled();
    });

    it("F4: response callback queued before abortRequest does not fire setConnected(true)", async () => {
      const h = installHttpHarness();
      h.client.connect();
      // Don't fire the response yet — simulate node:http queuing the
      // response callback internally before our abortRequest() runs.

      h.client.disconnect();
      h.connectionCb.mockClear();

      // Now fire the queued response with a 200. The callback closes over
      // the OLD `req`; this.request is now null (disconnect nulled it),
      // so the guard at the top of the response callback must destroy
      // the response and return before setConnected(true) can fire.
      h.fireResponse(200);
      await flushAsync();

      expect(h.client.isConnected()).toBe(false);
      expect(h.connectionCb).not.toHaveBeenCalled();
    });
  });

  describe("setConnected post-fatal guard", () => {
    it("stray setConnected(true) after fatal is suppressed", async () => {
      const h = installHttpHarness();
      h.client.connect();
      h.fireResponse(401);
      await flushAsync();

      expect(h.client.getStatus().fatal).toBe(true);
      expect(h.connectionCb).toHaveBeenCalledTimes(1);

      // Simulate a stray setConnected(true) (e.g., from a data handler
      // parsing a buffered frame between markFatal and res.destroy).
      // The post-fatal guard must suppress this flip-back.
      asFatalClient(h.client).setConnected(true);

      expect(h.client.getStatus().connected).toBe(false);
      expect(h.connectionCb).toHaveBeenCalledTimes(1);
    });
  });

  describe("socket close half-close detection", () => {
    it("res.on('close') without preceding end/error arms reconnect", async () => {
      vi.useFakeTimers();
      const h = installHttpHarness();
      h.client.connect();
      const res = h.fireResponse(200);
      await flushAsync();
      expect(h.client.isConnected()).toBe(true);

      res.handlers.close?.();

      expect(h.client.isConnected()).toBe(false);
      expect(hasPendingReconnectTimer(asFatalClient(h.client).backoff)).toBe(
        true,
      );
      expect(h.connectionCb.mock.calls.at(-1)?.[0]).toBe(false);
      expect(mockLogger.warn).toHaveBeenCalledWith(
        expect.objectContaining({ connectedDurationMs: expect.any(Number) }),
        expect.stringContaining("half-close"),
      );
    });

    it("res.on('close') after end is a no-op (no double reconnect, no warn log)", async () => {
      vi.useFakeTimers();
      const h = installHttpHarness();
      h.client.connect();
      const res = h.fireResponse(200);
      await flushAsync();

      res.handlers.end?.();
      const delayBefore = asFatalClient(h.client).backoff.currentDelay;
      const hadTimerBefore = hasPendingReconnectTimer(
        asFatalClient(h.client).backoff,
      );
      mockLogger.warn.mockClear();

      res.handlers.close?.();

      expect(asFatalClient(h.client).backoff.currentDelay).toBe(delayBefore);
      expect(hasPendingReconnectTimer(asFatalClient(h.client).backoff)).toBe(
        hadTimerBefore,
      );
      expect(mockLogger.warn).not.toHaveBeenCalledWith(
        expect.stringContaining("half-close"),
      );
    });

    it("res.on('close') after fatal 401 is a no-op", async () => {
      const h = installHttpHarness();
      h.client.connect();
      const res = h.fireResponse(401);
      await flushAsync();

      expect(h.client.getStatus().fatal).toBe(true);
      const cbCallsBefore = h.connectionCb.mock.calls.length;

      res.handlers.close?.();

      expect(h.client.getStatus().fatal).toBe(true);
      expect(hasPendingReconnectTimer(asFatalClient(h.client).backoff)).toBe(
        false,
      );
      expect(asFatalClient(h.client).backoff.active).toBe(false);
      expect(h.connectionCb.mock.calls.length).toBe(cbCallsBefore);
    });

    it("stale lifecycle: close fired on old res after connect() is short-circuited", async () => {
      vi.useFakeTimers();
      const h = installHttpHarness();
      h.client.connect();
      const resA = h.fireResponse(200);
      await flushAsync();

      h.client.connect();
      h.fireResponse(200);
      await flushAsync();
      expect(h.client.isConnected()).toBe(true);
      h.connectionCb.mockClear();

      resA.handlers.close?.();

      expect(h.client.isConnected()).toBe(true);
      expect(h.connectionCb).not.toHaveBeenCalled();
    });

    it("normal close-after-end does not emit the half-close warn log", async () => {
      vi.useFakeTimers();
      const h = installHttpHarness();
      h.client.connect();
      const res = h.fireResponse(200);
      await flushAsync();

      res.handlers.end?.();
      mockLogger.warn.mockClear();

      res.handlers.close?.();

      expect(mockLogger.warn).not.toHaveBeenCalledWith(
        expect.stringContaining("half-close"),
      );
    });
  });

  describe("reconnect stability gate (#87)", () => {
    afterEach(() => {
      // rio/vitest.config.ts does not set `restoreMocks: true`, so the
      // `vi.spyOn(Math, "random")` calls inside these tests would otherwise
      // leak into later describe blocks and change jitter behavior. Scope
      // the cleanup to this block so we do not stomp on mocks established
      // by outer `beforeEach` / `afterEach` hooks.
      vi.restoreAllMocks();
    });

    it("HTTP 200 arms a stability timer; currentDelay does NOT reset until 10s have elapsed", async () => {
      vi.useFakeTimers();
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const h = installHttpHarness();

      // Seed an escalated delay via two real schedule-and-fire pumps.
      // 3000 → 4500 → 6750.
      asFatalClient(h.client).backoff.resume();
      asFatalClient(h.client).backoff.schedule(() => {});
      vi.advanceTimersByTime(3000);
      asFatalClient(h.client).backoff.schedule(() => {});
      vi.advanceTimersByTime(4500);
      expect(asFatalClient(h.client).backoff.currentDelay).toBe(6750);

      // Connect and deliver a 200 — markStable() arms the stability timer
      // but does NOT reset currentDelay synchronously under stabilityMs > 0.
      h.client.connect();
      h.fireResponse(200);
      await flushAsync();

      expect(asFatalClient(h.client).backoff.currentDelay).toBe(6750);

      vi.advanceTimersByTime(9_999);
      expect(asFatalClient(h.client).backoff.currentDelay).toBe(6750);

      vi.advanceTimersByTime(1);
      expect(asFatalClient(h.client).backoff.currentDelay).toBe(3000);

      h.client.disconnect();
    });

    it("mid-window SSE drop cancels the stability timer and preserves the escalated delay", async () => {
      vi.useFakeTimers();
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const h = installHttpHarness();

      asFatalClient(h.client).backoff.resume();
      asFatalClient(h.client).backoff.schedule(() => {});
      vi.advanceTimersByTime(3000);
      asFatalClient(h.client).backoff.schedule(() => {});
      vi.advanceTimersByTime(4500);
      expect(asFatalClient(h.client).backoff.currentDelay).toBe(6750);

      h.client.connect();
      const res = h.fireResponse(200);
      await flushAsync();
      // markStable armed, but delay still escalated.
      expect(asFatalClient(h.client).backoff.currentDelay).toBe(6750);

      // Halfway through the stability window, drop the SSE stream via
      // res.on('end'). The site's end handler calls scheduleStreamRetry,
      // which invokes backoff.schedule(). schedule() cancels the pending
      // stability timer (invalidateStabilityTimer bumps the generation),
      // so the reset path cannot fire — the escalated delay must survive.
      vi.advanceTimersByTime(5_000);
      res.handlers.end?.();

      // The schedule() call stepped currentDelay further (6750 → 10125).
      // The key invariant is: NOT collapsed to base (3000).
      expect(asFatalClient(h.client).backoff.currentDelay).not.toBe(3000);

      // Advance past where the stability timer would have fired: the
      // cancelled timer must NOT resurrect the reset path.
      vi.advanceTimersByTime(10_000);
      expect(asFatalClient(h.client).backoff.currentDelay).not.toBe(3000);

      h.client.disconnect();
    });

    it("connect() re-entry while a stability timer is pending invalidates the prior cycle's timer", async () => {
      // Scenario: a prior SSE stream is still inside its stability window
      // when `connect()` is re-entered. `backoff.resume()` at the top of
      // connect() must invalidate the pending stability timer so a stale
      // callback cannot collapse the escalated delay after the new cycle
      // has escalated it. Covers the "both entry paths" scenario from #87.
      vi.useFakeTimers();
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const h = installHttpHarness();

      // Seed escalated delay.
      asFatalClient(h.client).backoff.resume();
      asFatalClient(h.client).backoff.schedule(() => {});
      vi.advanceTimersByTime(3000);
      asFatalClient(h.client).backoff.schedule(() => {});
      vi.advanceTimersByTime(4500);
      expect(asFatalClient(h.client).backoff.currentDelay).toBe(6750);

      // First stream: 200 arms the stability timer mid-flight.
      h.client.connect();
      h.fireResponse(200);
      await flushAsync();
      vi.advanceTimersByTime(2_000); // well under 10s

      // Caller-driven re-entry. resume() must invalidate the pending
      // stability timer so it cannot fire against the new cycle.
      h.client.connect();

      // Advance past where the prior stability timer would have fired.
      // With proper generation invalidation, `_currentDelay` must remain
      // at the escalated value (resume preserves it on purpose).
      vi.advanceTimersByTime(15_000);

      expect(asFatalClient(h.client).backoff.currentDelay).toBe(6750);

      h.client.disconnect();
    });
  });
});

describe("normalizeUnifiedState", () => {
  it("fills missing comms with undefined", () => {
    const normalized = normalizeUnifiedState({
      version: "1.0.0",
      revision: 1,
      status: {
        dcs_bios: { connected: false, stale: true, epoch: 0 },
        vaicom_state: { connected: false, stale: true, epoch: 0 },
        vaicom_events: { connected: false, stale: true, epoch: 0 },
        dcs_lua: { connected: false, stale: true, epoch: 0 },
        agent: { connected: false, stale: true, epoch: 0 },
      },
      snapshot: {
        phase: "",
        phase_confidence: 0,
      },
      bios: {},
      lua: {},
      derived: {
        power_state: "unknown",
        phase: "",
        phase_confidence: 0,
      },
    });

    expect(normalized.comms).toBeUndefined();
  });
});

describe("buildStateContextPrompt", () => {
  it("uses qualified cockpit fuel and IAS without BIOS values or optional diagnostics", () => {
    const state = qualifiedState();
    const before = structuredClone(state);
    const prompt = buildStateContextPrompt(state);
    expect(prompt).toContain("Fuel: 10000 lb (cockpit indication)");
    expect(prompt).toContain("250 knots IAS (cockpit indication)");
    expect(state).toEqual(before);
  });

  it.each([
    [
      0,
      "source-derived-transferred-carry-estimate",
      "transferred carry estimate",
      10000,
    ],
    [
      0,
      "source-derived-quantization-boundary-estimate",
      "quantization boundary estimate",
      10000,
    ],
    [
      0,
      "source-derived-carry-phase-overlap-estimate",
      "carry phase overlap estimate",
      10000,
    ],
    [1, "interpolated_handoff", "interpolated handoff estimate", 205],
    [
      1,
      "registered-scale-quantized-endpoint",
      "quantized endpoint estimate",
      80,
    ],
  ])("preserves qualification for output %i status %s", (index, status, qualification, reading) => {
    const state = qualifiedState();
    Object.assign(state.gauges.outputs[index], { status, reading });
    const units = index === 0 ? "lb" : "knots IAS";
    expect(buildStateContextPrompt(state)).toContain(
      `${reading} ${units} (cockpit indication; ${qualification})`,
    );
  });

  it("keeps Lua IAS precedence and unrelated flight formatting", () => {
    const state = qualifiedState();
    state.lua = { ias_kts: 350, altitude_ft: 15000, heading_rad: Math.PI };
    state.status.dcs_lua = { connected: true, stale: false, epoch: 1 };
    const prompt = buildStateContextPrompt(state);
    expect(prompt).toContain(
      "Aircraft state: altitude 15000 ft; IAS 350 knots IAS",
    );
    expect(prompt).not.toContain("180°");
    expect(prompt).not.toContain("250");
    expect(prompt).toContain("10000 lb (cockpit indication)");
  });

  const invalidOutputs = [
    { units: "wrong unit" },
    { output_index: 1 },
    { identifier: "unrelated instrument" },
    { status: "unavailable" },
    { status: "source-derived-arbitrary-estimate" },
    { status: "source-derived-display-estimate" },
    { status: "registered-geometry-visibility-edge-estimate" },
    { reading: null },
    { reading: Number.NaN },
    { reading: Number.POSITIVE_INFINITY },
    { reading: Number.NEGATIVE_INFINITY },
  ];
  it.each(
    [0, 1].flatMap((index) =>
      invalidOutputs.map((mutation) => ({ index, mutation })),
    ),
  )("omits only output $index for invalid $mutation", ({ index, mutation }) => {
    const state = qualifiedState();
    Object.assign(state.gauges.outputs[index], mutation);
    const prompt = buildStateContextPrompt(state);
    expect(prompt).not.toContain(index === 0 ? "10000" : "250");
    expect(prompt).toContain(index === 0 ? "250 knots IAS" : "10000 lb");
  });

  it.each([
    "missing batch",
    "missing source",
    "exporter mismatch",
    "aircraft mismatch",
    "unavailable batch",
    "disconnected",
    "stale",
  ])("omits gauge numerics for %s without resurrecting raw BIOS values", (failure) => {
    const state: UnifiedState = qualifiedState();
    const batch = state.gauges;
    if (!batch?.source) throw new Error("Missing qualified fixture source");
    const source = batch.source;
    state.bios = { PLT_FUEL_TOTAL_DISP: 10000, PLT_AIRSPEED_NEEDLE: 250 };
    switch (failure) {
      case "missing batch":
        delete state.gauges;
        break;
      case "missing source":
        batch.source = null;
        break;
      case "exporter mismatch":
        source.exporter_matches = false;
        break;
      case "aircraft mismatch":
        source.aircraft_matches = false;
        break;
      case "unavailable batch":
        batch.unavailable_reason = "expired";
        break;
      case "disconnected":
        state.status.dcs_bios.connected = false;
        break;
      case "stale":
        state.status.dcs_bios.stale = true;
        break;
    }
    const prompt = buildStateContextPrompt(state);
    expect(prompt).not.toContain("10000");
    expect(prompt).not.toContain("250");
  });

  it.each([
    true,
    false,
    1,
    "true",
  ])("preserves literal BINGO boolean %s", (bingo) => {
    const state = CoreStateClient.defaultState();
    state.bios = { PLT_WARN_BINGO: bingo };
    state.status.dcs_bios = { connected: true, stale: false, epoch: 1 };
    expect(
      buildStateContextPrompt(state).includes("BINGO indication: on"),
    ).toBe(bingo === true);
  });

  it("withdraws previous facts explicitly for default state", () => {
    expect(buildStateContextPrompt(CoreStateClient.defaultState())).toContain(
      "Withdraw all earlier facts",
    );
  });

  it("includes flight phase when known", () => {
    const state = CoreStateClient.defaultState();
    state.derived.phase = "Enroute";
    state.derived.phase_confidence = 0.9;
    state.status.dcs_bios = { connected: true, stale: false, epoch: 1 };
    state.status.dcs_lua = { connected: true, stale: false, epoch: 1 };

    const prompt = buildStateContextPrompt(state);
    expect(prompt).toContain("Enroute");
    expect(prompt).toContain("90%");
  });

  it("includes lua flight data when present", () => {
    const state = CoreStateClient.defaultState();
    state.lua = {
      altitude_ft: 15000,
      ias_kts: 350,
      heading_rad: (270 * Math.PI) / 180, // 270° west
    };
    state.status.dcs_lua = { connected: true, stale: false, epoch: 1 };

    const prompt = buildStateContextPrompt(state);
    expect(prompt).toContain("15000");
    expect(prompt).toContain("350");
    expect(prompt).not.toContain("270");
  });

  it("includes comms data when present", () => {
    const state = CoreStateClient.defaultState();
    state.comms = {
      mission: {},
      player: { callsign: "Sniper 1-1" },
      radios: [{ name: "UHF", frequency_mhz: 127.5 }],
      recipients: { ATC: [{ id_: 1001, callsign: "Batumi Tower" }] },
    };
    state.status.vaicom_state = { connected: true, stale: false, epoch: 1 };

    const prompt = buildStateContextPrompt(state);
    expect(prompt).toContain("Sniper 1-1");
    expect(prompt).toContain("127.5 MHz");
    expect(prompt).toContain('Known recipient: "ATC" "Batumi Tower"');
  });

  it("does not treat connected but stale sources as available", () => {
    const state = CoreStateClient.defaultState();
    state.status.dcs_bios.connected = true;

    const prompt = buildStateContextPrompt(state);
    expect(prompt).toContain("Cockpit indications: unavailable");
    expect(prompt).not.toContain("DCS-BIOS");
  });

  it("starts with 'Current DCS state:' header when non-empty", () => {
    const state = CoreStateClient.defaultState();
    state.derived.phase = "Startup";
    state.derived.phase_confidence = 0.8;

    const prompt = buildStateContextPrompt(state);
    expect(prompt.startsWith("Current DCS state:")).toBe(true);
  });
});

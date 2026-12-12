import { beforeEach, describe, expect, it } from "vitest";
import type { UnifiedState } from "../core/coreApi";
import { useWorldStore } from "../stores/worldStore";
import { coreContext } from "./coreContext";

function makeUnifiedState(revision: number): UnifiedState {
  return {
    version: "1.0",
    revision,
    status: {
      dcs_bios: { connected: false, stale: false, epoch: 0 },
      vaicom_state: { connected: false, stale: false, epoch: 0 },
      vaicom_events: { connected: false, stale: false, epoch: 0 },
      dcs_lua: { connected: false, stale: false, epoch: 0 },
      rio: { connected: false, stale: false, epoch: 0 },
    },
    snapshot: { phase: "Startup", phase_confidence: 0 },
    bios: {},
    lua: {},
    derived: { power_state: "unknown", phase: "Startup", phase_confidence: 0 },
  };
}

describe("worldStore raw state", () => {
  beforeEach(() => {
    useWorldStore.getState().reset();
  });

  it("commits raw state with revision gating", () => {
    expect(useWorldStore.getState().commitRawState(makeUnifiedState(2))).toBe(
      true,
    );
    expect(useWorldStore.getState().commitRawState(makeUnifiedState(1))).toBe(
      false,
    );
    expect(useWorldStore.getState().commitRawState(makeUnifiedState(3))).toBe(
      true,
    );

    expect(useWorldStore.getState().coreState?.revision).toBe(3);
    expect(useWorldStore.getState()._worldRevision).toBe(3);
  });

  it("starts a new revision sequence only for an identified snapshot", () => {
    const { commitRawState } = useWorldStore.getState();
    const a = { ...makeUnifiedState(100), context: coreContext("A") };
    const b = { ...makeUnifiedState(1), context: coreContext("B") };
    expect(commitRawState(makeUnifiedState(200))).toBe(true);
    expect(commitRawState(a)).toBe(false);
    expect(commitRawState(a, undefined, "snapshot")).toBe(true);
    expect(commitRawState(b)).toBe(false);
    expect(commitRawState(b, undefined, "snapshot")).toBe(true);
    expect(commitRawState({ ...a, revision: 101 })).toBe(false);
    expect(commitRawState(makeUnifiedState(300), undefined, "snapshot")).toBe(
      false,
    );
    expect(commitRawState({ ...b, revision: 0 })).toBe(false);
    expect(commitRawState(b)).toBe(true);
    expect(useWorldStore.getState().coreState).toBe(b);
  });

  it("does not expose lifecycle ownership", () => {
    const state = useWorldStore.getState() as unknown as Record<
      string,
      unknown
    >;

    expect(state.initialize).toBeUndefined();
    expect(state.coreConnected).toBeUndefined();
    expect(state.reconnecting).toBeUndefined();
    expect(state.reconnectAttempt).toBeUndefined();
    expect(state.retryNow).toBeUndefined();
    expect(state.processStatus).toBeUndefined();
    expect(state.pttState).toBeUndefined();
    expect(state.audioHealth).toBeUndefined();
  });
});

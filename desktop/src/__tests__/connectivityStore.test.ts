import { beforeEach, describe, expect, it } from "vitest";
import type { ConnectivityChangedPayload } from "../contracts/ConnectivityChangedPayload";
import type { ProcessStatus } from "../core/processApi";
import { useConnectivityStore } from "../stores/connectivityStore";

function makeSourceStatus(connected: boolean) {
  return { connected, stale: false, epoch: connected ? 2 : 1 };
}

function makeConnectivity(connected = true): ConnectivityChangedPayload {
  return {
    dcs_bios: makeSourceStatus(connected),
    vaicom_state: makeSourceStatus(connected),
    vaicom_events: makeSourceStatus(connected),
    dcs_lua: makeSourceStatus(connected),
    rio: makeSourceStatus(connected),
  };
}

function makeProcessStatus(name = "rio"): ProcessStatus[] {
  return [
    {
      name,
      state: "Running",
      pid: 42,
      uptime_seconds: 12,
    },
  ];
}

beforeEach(() => {
  useConnectivityStore.getState().reset();
});

describe("connectivityStore", () => {
  it("starts with domain-only initial state", () => {
    const state = useConnectivityStore.getState();

    expect(state.connectivity).toBeNull();
    expect(state.processStatus).toEqual([]);
  });

  it("commits staged hydrated connectivity and process status", () => {
    const connectivity = makeConnectivity();
    const processStatus = makeProcessStatus();

    useConnectivityStore.getState().commitHydratedConnectivity(connectivity);
    useConnectivityStore.getState().commitHydratedProcessStatus(processStatus);

    expect(useConnectivityStore.getState().connectivity).toBe(connectivity);
    expect(useConnectivityStore.getState().processStatus).toBe(processStatus);
  });

  it("applies gated connectivity and process status events only when allowed", () => {
    const initialConnectivity = makeConnectivity(false);
    const eventConnectivity = makeConnectivity(true);
    const initialProcessStatus = makeProcessStatus("initial");
    const eventProcessStatus = makeProcessStatus("event");

    useConnectivityStore
      .getState()
      .commitHydratedConnectivity(initialConnectivity);
    useConnectivityStore
      .getState()
      .commitHydratedProcessStatus(initialProcessStatus);

    useConnectivityStore
      .getState()
      .applyConnectivityEvent(eventConnectivity, false);
    useConnectivityStore
      .getState()
      .applyProcessStatusEvent(eventProcessStatus, false);

    expect(useConnectivityStore.getState().connectivity).toBe(
      initialConnectivity,
    );
    expect(useConnectivityStore.getState().processStatus).toBe(
      initialProcessStatus,
    );

    useConnectivityStore
      .getState()
      .applyConnectivityEvent(eventConnectivity, true);
    useConnectivityStore
      .getState()
      .applyProcessStatusEvent(eventProcessStatus, true);

    expect(useConnectivityStore.getState().connectivity).toBe(
      eventConnectivity,
    );
    expect(useConnectivityStore.getState().processStatus).toBe(
      eventProcessStatus,
    );
  });

  it("does not expose Core lifecycle fields or actions", () => {
    const state = useConnectivityStore.getState() as unknown as Record<
      string,
      unknown
    >;

    expect(state.coreConnected).toBeUndefined();
    expect(state.reconnecting).toBeUndefined();
    expect(state.reconnectAttempt).toBeUndefined();
    expect(state.retryNow).toBeUndefined();
    expect(state.retryController).toBeUndefined();
    expect(state.initialize).toBeUndefined();
  });
});

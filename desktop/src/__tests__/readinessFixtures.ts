import type { ConnectivityChangedPayload } from "../contracts/ConnectivityChangedPayload";
import { useConnectionStore } from "../stores/connectionStore";
import { useConnectivityStore } from "../stores/connectivityStore";
import { useFlightStore } from "../stores/flightStore";

const connectedSource = { connected: true, stale: false, epoch: 0 };
const connectivity: ConnectivityChangedPayload = {
  dcs_bios: connectedSource,
  vaicom_state: connectedSource,
  vaicom_events: connectedSource,
  dcs_lua: connectedSource,
  rio: connectedSource,
};

export const connectionCases = [
  { name: "initial hydration", coreConnected: false, hydratedOnce: false },
  {
    name: "disconnected after hydration",
    coreConnected: false,
    hydratedOnce: true,
  },
] as const;

export const audioCases = [
  {
    name: "inactive capture",
    measurements: {
      capture_active: false,
      rms_level: 0,
      dropped_drain_chunks: 0,
    },
    level: "Not checked",
    levelIndicator: "advisory",
    drops: "No drops",
    dropsIndicator: "ok",
  },
  {
    name: "pending level",
    measurements: { capture_active: true, dropped_drain_chunks: 0 },
    level: "Waiting for input level",
    levelIndicator: "advisory",
    drops: "No drops",
    dropsIndicator: "ok",
  },
  {
    name: "missing drop counter",
    measurements: { capture_active: true, rms_level: 0.42 },
    level: "Input signal detected (RMS 42.0%)",
    levelIndicator: "ok",
    drops: "Unavailable",
    dropsIndicator: "advisory",
  },
  {
    name: "measured silence",
    measurements: {
      capture_active: true,
      rms_level: 0,
      dropped_drain_chunks: 0,
    },
    level: "No signal detected",
    levelIndicator: "error",
    drops: "No drops",
    dropsIndicator: "ok",
  },
  {
    name: "positive level and zero drops",
    measurements: {
      capture_active: true,
      rms_level: 0.42,
      dropped_drain_chunks: 0,
    },
    level: "Input signal detected (RMS 42.0%)",
    levelIndicator: "ok",
    drops: "No drops",
    dropsIndicator: "ok",
  },
  {
    name: "confirmed drops",
    measurements: {
      capture_active: true,
      rms_level: 0.42,
      dropped_drain_chunks: 7,
    },
    level: "Input signal detected (RMS 42.0%)",
    levelIndicator: "ok",
    drops: "7 chunk(s) dropped",
    dropsIndicator: "error",
  },
] as const;

const unboundPtt = {
  display_name: "Unbound",
  button: { device_uuid: null, device_name: "Keyboard", button_code: 0 },
};

export function setReadyChecks(
  measurements: (typeof audioCases)[number]["measurements"],
  rioBlocked: boolean,
) {
  useConnectionStore.setState({ coreConnected: true, hydratedOnce: true });
  useConnectivityStore.setState({
    connectivity: {
      ...connectivity,
      rio: { ...connectedSource, connected: !rioBlocked },
    },
    processStatus: [],
  });
  useFlightStore.setState({
    pttState: {
      active_channel: null,
      bindings: {
        TX1: {
          display_name: "Space",
          button: {
            device_uuid: null,
            device_name: "Keyboard",
            button_code: 32,
          },
        },
        TX2: unboundPtt,
        TX3: unboundPtt,
        TX4: unboundPtt,
      },
      is_listening: false,
      listening_channel: null,
    },
    audioHealth: {
      is_running: true,
      is_ptt_active: false,
      device_name: "Fixture mic",
      dropped_drain_chunks_16k: 0,
      error_flag: false,
      last_error: null,
      mixer_error_flag: false,
      mixer_last_error: null,
      ...measurements,
    },
  });
}

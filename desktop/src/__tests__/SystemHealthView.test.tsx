import { cleanup, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { SystemHealthView } from "../components/views/SystemHealthView";
import type { ConnectivityChangedPayload } from "../contracts/ConnectivityChangedPayload";
import type { AudioHealthSnapshot, UnifiedState } from "../core/coreApi";
import { useConnectionStore } from "../stores/connectionStore";
import { useConnectivityStore } from "../stores/connectivityStore";
import { useFlightStore } from "../stores/flightStore";
import type { AudioHealthPayload } from "../stores/types";

const { getVrHealth } = vi.hoisted(() => ({ getVrHealth: vi.fn() }));

vi.mock("../core/vrApi", () => ({
  getVrHealth,
}));

// ── Helpers ────────────────────────────────────────────────────────────────

function makeUnifiedState(audio?: AudioHealthSnapshot): UnifiedState {
  return {
    version: "1.0",
    revision: 1,
    status: {
      dcs_bios: { connected: false, stale: false, epoch: 0 },
      vaicom_state: { connected: false, stale: false, epoch: 0 },
      vaicom_events: { connected: false, stale: false, epoch: 0 },
      dcs_lua: { connected: false, stale: false, epoch: 0 },
      rio: { connected: false, stale: false, epoch: 0 },
    },
    snapshot: { phase: "Startup", phase_confidence: 0 },
    audio,
    bios: {},
    lua: {},
    derived: { power_state: "unknown", phase: "Startup", phase_confidence: 0 },
  };
}

function defaultAudio(
  overrides: Partial<AudioHealthSnapshot> = {},
): AudioHealthSnapshot {
  return {
    capture_active: false,
    device_name: null,
    rms_level: 0,
    ptt_active: false,
    dropped_spsc_samples: 0,
    dropped_drain_chunks: 0,
    dropped_drain_chunks_16k: 0,
    error_flag: false,
    last_error: null,
    mixer_error_flag: false,
    mixer_last_error: null,
    ...overrides,
  };
}

function audioHealthPayload(audio: AudioHealthSnapshot): AudioHealthPayload {
  return {
    is_running: audio.capture_active,
    is_ptt_active: audio.ptt_active,
    device_name: audio.device_name ?? null,
    rms_level: audio.rms_level,
    capture_active: audio.capture_active,
    dropped_drain_chunks: audio.dropped_drain_chunks,
    dropped_drain_chunks_16k: audio.dropped_drain_chunks_16k,
    error_flag: audio.error_flag,
    last_error: audio.last_error ?? null,
    mixer_error_flag: audio.mixer_error_flag,
    mixer_last_error: audio.mixer_last_error ?? null,
  };
}

function connectivityFromState(
  coreState: UnifiedState | null,
): ConnectivityChangedPayload | null {
  if (!coreState) {
    return null;
  }
  return {
    dcs_bios: coreState.status.dcs_bios,
    vaicom_state: coreState.status.vaicom_state,
    vaicom_events: coreState.status.vaicom_events,
    dcs_lua: coreState.status.dcs_lua,
    rio: coreState.status.rio,
  };
}

function setupDefaults(coreState: UnifiedState | null = null) {
  const audio = coreState?.audio;
  useConnectionStore.setState({
    coreConnected: coreState != null,
    hydratedOnce: coreState != null,
  });
  useConnectivityStore.setState({
    connectivity: connectivityFromState(coreState),
    processStatus: [],
  });
  useFlightStore.setState({
    pttState: null,
    audioHealth: audio ? audioHealthPayload(audio) : null,
  });
}

// ── Tests ─────────────────────────────────────────────────────────────────

describe("SystemHealthView — Audio Level check", () => {
  beforeEach(() => {
    cleanup();
    useConnectionStore.getState().reset();
    useConnectivityStore.getState().reset();
    useFlightStore.getState().reset();
    getVrHealth.mockRejectedValue(new Error("VR unavailable"));
  });

  it("shows Audio Level advisory when capture inactive", () => {
    setupDefaults(
      makeUnifiedState(defaultAudio({ capture_active: false, rms_level: 0 })),
    );
    render(<SystemHealthView />);
    expect(screen.getByText("Audio Level")).toBeDefined();
    const row = screen
      .getByText("Audio Level")
      .closest(".system-health-check-item");
    expect(
      row?.querySelector(".system-health-indicator")?.textContent,
    ).toContain("!");
  });

  it("keeps failures visible and groups other checks in closed disclosures", () => {
    setupDefaults(makeUnifiedState(defaultAudio()));
    render(<SystemHealthView />);
    expect(screen.getByText("Rio connection").closest("details")).toBeNull();
    for (const label of ["Core API", "Audio Level"]) {
      const group = screen.getByText(label).closest("details");
      expect(group).toBeInstanceOf(HTMLDetailsElement);
      expect(group?.open).toBe(false);
    }
  });

  it("shows Audio Level ok when capture active and rms > 0", () => {
    setupDefaults(
      makeUnifiedState(defaultAudio({ capture_active: true, rms_level: 0.42 })),
    );
    render(<SystemHealthView />);
    expect(screen.getByText("Audio Level")).toBeDefined();
    const row = screen
      .getByText("Audio Level")
      .closest(".system-health-check-item");
    expect(
      row?.querySelector(".system-health-indicator")?.textContent,
    ).toContain("✔");
    expect(row?.textContent).toContain("42.0%");
  });

  it("shows Audio Level error when capture active but rms is 0", () => {
    setupDefaults(
      makeUnifiedState(defaultAudio({ capture_active: true, rms_level: 0 })),
    );
    render(<SystemHealthView />);
    expect(screen.getByText("Audio Level")).toBeDefined();
    const row = screen
      .getByText("Audio Level")
      .closest(".system-health-check-item");
    expect(
      row?.querySelector(".system-health-indicator")?.textContent,
    ).toContain("✖");
    expect(row?.textContent).toContain("No signal detected");
  });

  it("shows Audio Level advisory when audio field absent from coreState", () => {
    setupDefaults(makeUnifiedState(undefined));
    render(<SystemHealthView />);
    expect(screen.getByText("Audio Level")).toBeDefined();
    const row = screen
      .getByText("Audio Level")
      .closest(".system-health-check-item");
    expect(
      row?.querySelector(".system-health-indicator")?.textContent,
    ).toContain("!");
  });
});

describe("SystemHealthView — VR diagnostics", () => {
  beforeEach(() => {
    cleanup();
    useConnectionStore.getState().reset();
    useConnectivityStore.getState().reset();
    useFlightStore.getState().reset();
    getVrHealth.mockReset();
  });

  it("shows an advisory for an unknown consumer instead of a passing renderer", async () => {
    getVrHealth.mockResolvedValue({
      producer_available: true,
      producer_alive: true,
      snapshot_age_ms: 250,
      last_payload_age_ms: null,
      last_publication_age_ms: null,
      consumer_liveness_known: false,
      consumer_alive: false,
    });
    setupDefaults(makeUnifiedState(defaultAudio()));

    render(<SystemHealthView />);

    await waitFor(() => {
      expect(screen.getByText("VR Consumer Observation")).toBeDefined();
    });
    const row = screen
      .getByText("VR Consumer Observation")
      .closest(".system-health-check-item");
    expect(
      row?.querySelector(".system-health-indicator")?.textContent,
    ).toContain("!");
    expect(row?.textContent).toContain("Unknown in Protocol v4");
  });
});

describe("SystemHealthView — Audio Drops check", () => {
  beforeEach(() => {
    cleanup();
    useConnectionStore.getState().reset();
    useConnectivityStore.getState().reset();
    useFlightStore.getState().reset();
  });

  it("shows Audio Drops ok when dropped_drain_chunks is 0", () => {
    setupDefaults(makeUnifiedState(defaultAudio({ dropped_drain_chunks: 0 })));
    render(<SystemHealthView />);
    expect(screen.getByText("Audio Drops")).toBeDefined();
    const row = screen
      .getByText("Audio Drops")
      .closest(".system-health-check-item");
    expect(
      row?.querySelector(".system-health-indicator")?.textContent,
    ).toContain("✔");
    expect(row?.textContent).toContain("No drops");
  });

  it("shows Audio Drops error when dropped_drain_chunks > 0", () => {
    setupDefaults(makeUnifiedState(defaultAudio({ dropped_drain_chunks: 7 })));
    render(<SystemHealthView />);
    expect(screen.getByText("Audio Drops")).toBeDefined();
    const row = screen
      .getByText("Audio Drops")
      .closest(".system-health-check-item");
    expect(
      row?.querySelector(".system-health-indicator")?.textContent,
    ).toContain("✖");
    expect(row?.textContent).toContain("7 chunk(s) dropped");
  });

  it("shows Audio Drops advisory when audio field absent", () => {
    setupDefaults(makeUnifiedState(undefined));
    render(<SystemHealthView />);
    expect(screen.getByText("Audio Drops")).toBeDefined();
    const row = screen
      .getByText("Audio Drops")
      .closest(".system-health-check-item");
    expect(
      row?.querySelector(".system-health-indicator")?.textContent,
    ).toContain("!");
  });
});

import { cleanup, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
import { SystemHealthView } from "../components/views/SystemHealthView";
import type { AudioHealthSnapshot, UnifiedState } from "../core/coreApi";
import type { AudioHealthPayload } from "../stores/types";
import { useWorldStore } from "../stores/worldStore";

// ── Helpers ────────────────────────────────────────────────────────────────

function makeUnifiedState(audio?: AudioHealthSnapshot): UnifiedState {
  return {
    version: "1.0",
    revision: 1,
    status: {
      dcsBios: { connected: false, stale: false, epoch: 0 },
      vaicomState: { connected: false, stale: false, epoch: 0 },
      vaicomEvents: { connected: false, stale: false, epoch: 0 },
      dcsLua: { connected: false, stale: false, epoch: 0 },
      rio: { connected: false, stale: false, epoch: 0 },
    },
    snapshot: { kinematics: {}, phase: "startup", phase_confidence: 0 },
    audio,
    engine: {},
    fuel: {},
    controls: {},
    systems: {},
    warnings: {},
    armament: {},
    identity: {},
    power_state: null,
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

function setupDefaults(coreState: UnifiedState | null = null) {
  const audio = coreState?.audio;
  useWorldStore.setState({
    coreState,
    coreConnected: coreState != null,
    processStatus: [],
    pttState: null,
    audioHealth: audio ? audioHealthPayload(audio) : null,
  });
}

// ── Tests ─────────────────────────────────────────────────────────────────

describe("SystemHealthView — Audio Level check", () => {
  beforeEach(() => {
    cleanup();
    useWorldStore.setState({
      coreState: null,
      coreConnected: false,
      processStatus: [],
      pttState: null,
      audioHealth: null,
    });
  });

  it("shows Audio Level ok when capture inactive", () => {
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
    ).toContain("✔");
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

  it("shows Audio Level ok when audio field absent from coreState", () => {
    setupDefaults(makeUnifiedState(undefined));
    render(<SystemHealthView />);
    expect(screen.getByText("Audio Level")).toBeDefined();
    const row = screen
      .getByText("Audio Level")
      .closest(".system-health-check-item");
    expect(
      row?.querySelector(".system-health-indicator")?.textContent,
    ).toContain("✔");
  });
});

describe("SystemHealthView — Audio Drops check", () => {
  beforeEach(() => {
    cleanup();
    useWorldStore.setState({
      coreState: null,
      coreConnected: false,
      processStatus: [],
      pttState: null,
      audioHealth: null,
    });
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

  it("shows Audio Drops ok when audio field absent", () => {
    setupDefaults(makeUnifiedState(undefined));
    render(<SystemHealthView />);
    expect(screen.getByText("Audio Drops")).toBeDefined();
    const row = screen
      .getByText("Audio Drops")
      .closest(".system-health-check-item");
    expect(
      row?.querySelector(".system-health-indicator")?.textContent,
    ).toContain("✔");
  });
});

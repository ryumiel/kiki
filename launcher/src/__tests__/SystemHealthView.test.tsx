import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, waitFor, cleanup } from "@testing-library/react";
import { SystemHealthView } from "../components/views/SystemHealthView";

// ── Mocks ─────────────────────────────────────────────────────────────────

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("../core/processApi", () => ({
  getProcessStatus: vi.fn(),
}));

vi.mock("../core/audioApi", () => ({
  getAudioCaptureStatus: vi.fn(),
}));

vi.mock("../core/pttApi", () => ({
  getPttState: vi.fn(),
}));

vi.mock("../core/coreApi", () => ({
  getState: vi.fn(),
}));

import * as processApi from "../core/processApi";
import * as audioApi from "../core/audioApi";
import * as pttApi from "../core/pttApi";
import * as coreApi from "../core/coreApi";
import type { UnifiedState, AudioHealthSnapshot } from "../core/coreApi";

const mockedProcessApi = vi.mocked(processApi);
const mockedAudioApi = vi.mocked(audioApi);
const mockedPttApi = vi.mocked(pttApi);
const mockedCoreApi = vi.mocked(coreApi);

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
      agent: { connected: false, stale: false, epoch: 0 },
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
    power_state: {},
  };
}

function defaultAudio(overrides: Partial<AudioHealthSnapshot> = {}): AudioHealthSnapshot {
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
    ...overrides,
  };
}

function setupDefaults(coreState: UnifiedState | null = null) {
  mockedProcessApi.getProcessStatus.mockResolvedValue([]);
  // `null as never` signals to the type system that this mock intentionally
  // returns null to simulate an unloaded state; the component handles null
  // gracefully and this avoids widening the production return type to include null.
  mockedAudioApi.getAudioCaptureStatus.mockResolvedValue(null as never);
  mockedPttApi.getPttState.mockResolvedValue(null as never);
  mockedCoreApi.getState.mockResolvedValue(coreState as never);
}

// ── Tests ─────────────────────────────────────────────────────────────────

describe("SystemHealthView — Audio Level check", () => {
  beforeEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  it("shows Audio Level ok when capture inactive", async () => {
    setupDefaults(makeUnifiedState(defaultAudio({ capture_active: false, rms_level: 0 })));
    render(<SystemHealthView />);
    await waitFor(() => {
      expect(screen.getByText("Audio Level")).toBeDefined();
    });
    const row = screen.getByText("Audio Level").closest(".system-health-check-item");
    expect(row?.querySelector(".system-health-indicator")?.textContent).toContain("✔");
  });

  it("shows Audio Level ok when capture active and rms > 0", async () => {
    setupDefaults(
      makeUnifiedState(defaultAudio({ capture_active: true, rms_level: 0.42 })),
    );
    render(<SystemHealthView />);
    await waitFor(() => {
      expect(screen.getByText("Audio Level")).toBeDefined();
    });
    const row = screen.getByText("Audio Level").closest(".system-health-check-item");
    expect(row?.querySelector(".system-health-indicator")?.textContent).toContain("✔");
    expect(row?.textContent).toContain("42.0%");
  });

  it("shows Audio Level error when capture active but rms is 0", async () => {
    setupDefaults(
      makeUnifiedState(defaultAudio({ capture_active: true, rms_level: 0 })),
    );
    render(<SystemHealthView />);
    await waitFor(() => {
      expect(screen.getByText("Audio Level")).toBeDefined();
    });
    const row = screen.getByText("Audio Level").closest(".system-health-check-item");
    expect(row?.querySelector(".system-health-indicator")?.textContent).toContain("✖");
    expect(row?.textContent).toContain("No signal detected");
  });

  it("shows Audio Level ok when audio field absent from coreState", async () => {
    setupDefaults(makeUnifiedState(undefined));
    render(<SystemHealthView />);
    await waitFor(() => {
      expect(screen.getByText("Audio Level")).toBeDefined();
    });
    const row = screen.getByText("Audio Level").closest(".system-health-check-item");
    expect(row?.querySelector(".system-health-indicator")?.textContent).toContain("✔");
  });
});

describe("SystemHealthView — Audio Drops check", () => {
  beforeEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  it("shows Audio Drops ok when dropped_drain_chunks is 0", async () => {
    setupDefaults(makeUnifiedState(defaultAudio({ dropped_drain_chunks: 0 })));
    render(<SystemHealthView />);
    await waitFor(() => {
      expect(screen.getByText("Audio Drops")).toBeDefined();
    });
    const row = screen.getByText("Audio Drops").closest(".system-health-check-item");
    expect(row?.querySelector(".system-health-indicator")?.textContent).toContain("✔");
    expect(row?.textContent).toContain("No drops");
  });

  it("shows Audio Drops error when dropped_drain_chunks > 0", async () => {
    setupDefaults(makeUnifiedState(defaultAudio({ dropped_drain_chunks: 7 })));
    render(<SystemHealthView />);
    await waitFor(() => {
      expect(screen.getByText("Audio Drops")).toBeDefined();
    });
    const row = screen.getByText("Audio Drops").closest(".system-health-check-item");
    expect(row?.querySelector(".system-health-indicator")?.textContent).toContain("✖");
    expect(row?.textContent).toContain("7 chunk(s) dropped");
  });

  it("shows Audio Drops ok when audio field absent", async () => {
    setupDefaults(makeUnifiedState(undefined));
    render(<SystemHealthView />);
    await waitFor(() => {
      expect(screen.getByText("Audio Drops")).toBeDefined();
    });
    const row = screen.getByText("Audio Drops").closest(".system-health-check-item");
    expect(row?.querySelector(".system-health-indicator")?.textContent).toContain("✔");
  });
});

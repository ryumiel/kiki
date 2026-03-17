import { cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { VrOverlaySettings } from "../components/settings/VrOverlaySettings";

// ── Mocks ─────────────────────────────────────────────────────────────────

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("../core/settingsApi", () => ({
  getSettings: vi.fn(),
  saveSettings: vi.fn(),
}));

vi.mock("../core/vrApi", () => ({
  updateVrPreview: vi.fn(),
  launchPreview: vi.fn(),
  stopPreview: vi.fn(),
  listVrProfiles: vi.fn().mockResolvedValue([
    { id: "minimal", label: "Minimal" },
    { id: "standard", label: "Standard" },
    { id: "full_hud", label: "Full HUD" },
    { id: "custom", label: "Custom" },
  ]),
  getActiveVrProfile: vi.fn().mockResolvedValue("standard"),
  applyVrProfile: vi.fn(),
}));

import * as settingsApi from "../core/settingsApi";

const mockedSettingsApi = vi.mocked(settingsApi);

const defaultVrSettings = {
  safe_zone_deg: 5.0,
  cylinder_radius_m: 1.5,
  cylinder_vertical_offset_m: 0.0,
  theme_preset: "dark",
  style_overrides: {
    subtitle_font_size: null,
    comms_font_size: null,
    checklist_font_size: null,
    padding_px: null,
    bg_color: null,
    text_color: null,
    border_color: null,
    opacity: null,
  },
  subtitle: {
    enabled: true,
    anchor: "bottom-center",
    max_stack: 1,
    dismiss_ms: 5000,
    width_m: 1.05,
    depth_m: 0.2,
    slice_count: 8,
  },
  comms_card: {
    enabled: true,
    anchor: "bottom-left",
    max_stack: 2,
    dismiss_ms: 8000,
    width_m: 0.95,
    depth_m: 0.34,
    slice_count: 8,
  },
  checklist: {
    enabled: true,
    anchor: "middle-right",
    max_stack: 1,
    dismiss_ms: 0,
    width_m: 0.95,
    depth_m: 0.36,
    slice_count: 8,
  },
  dnd_phases: ["Approach", "Landing"],
};

beforeEach(() => {
  vi.clearAllMocks();
  mockedSettingsApi.getSettings.mockResolvedValue({ vr: defaultVrSettings });
});

afterEach(() => {
  cleanup();
});

describe("VrOverlaySettings", () => {
  it("does not render Advanced Styling expander", async () => {
    render(<VrOverlaySettings />);
    await waitFor(() => {
      expect(screen.queryByText(/Advanced Styling/i)).toBeNull();
    });
  });

  it("does not render Preview Config button", async () => {
    render(<VrOverlaySettings />);
    await waitFor(() => {
      expect(screen.queryByText(/Preview Config/i)).toBeNull();
    });
  });

  it("renders core settings controls", async () => {
    render(<VrOverlaySettings />);
    await waitFor(() => {
      expect(screen.getByText("VR Overlay Config")).toBeTruthy();
      expect(screen.getByText("Launch Preview")).toBeTruthy();
      // Save button replaced by auto-save with inline indicator
      expect(screen.getByText(/✓ Saved|Saving\.\.\./)).toBeTruthy();
    });
  });
});

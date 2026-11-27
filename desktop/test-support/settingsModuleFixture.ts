import { vi } from "vitest";
import type { ConfigurationCommit } from "../src/contracts/ConfigurationCommit";
import type { ConfigurationSnapshot } from "../src/contracts/ConfigurationSnapshot";
import type { LeaseStatusSnapshot } from "../src/contracts/LeaseStatusSnapshot";
import type { Settings } from "../src/contracts/Settings";
import type { SettingsChoices } from "../src/contracts/SettingsChoices";
import type { SettingsLease } from "../src/contracts/SettingsLease";
import type {
  SettingsHostAdapter,
  SettingsOperations,
} from "../src/core/settingsHost";

const zone = {
  enabled: true,
  anchor: "bottom-center",
  max_stack: 1,
  dismiss_ms: 5000,
  width_m: 1,
  depth_m: 0.2,
  slice_count: 8,
};
const defaults: Settings = {
  version: 3,
  settings_folder: null,
  audio: {
    input_device: null,
    output_device: null,
    input_volume: 1,
    output_volume: 1,
    rio_volume: 1,
    sfx_volume: 1,
    system_volume: 1,
  },
  ptt: { enabled: true, bindings: {} },
  dcs: { install_path: null, saved_games_path: null, auto_detect: true },
  services: { auto_start: true, start_on_boot: false },
  xai: { voice: null, model: null, reasoning_effort: "high" },
  vr: {
    safe_zone_deg: 5,
    cylinder_radius_m: 1.5,
    cylinder_vertical_offset_m: 0,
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
    subtitle: zone,
    comms_card: zone,
    checklist: zone,
    dnd_phases: ["Approach"],
    earcons: { enabled: true, volume: 1 },
    accessibility: { shape_coding: false, font_size_preset: "readable" },
  },
  speech_session_timeout_secs: 20,
  speech_recognition_confidence_threshold: 0.3,
};
export function fixture() {
  let settings = structuredClone(defaults),
    revision = 1;
  const adapter: SettingsOperations = {
    read: vi.fn(async (resource) => {
      if (resource.resource === "runtime_settings")
        return {
          resource,
          revision: String(revision),
          defaults: false,
          document: {
            kind: "runtime_settings",
            value: structuredClone(settings),
          },
        } satisfies ConfigurationSnapshot;
      if (resource.resource === "runtime_environment")
        throw new Error("environment unavailable");
      return {
        resource,
        revision: "aircraft",
        defaults: true,
        document: { kind: "aircraft_bindings", value: {} },
      } satisfies ConfigurationSnapshot;
    }),
    update: vi.fn(async (update) => {
      if (update.expected_revision !== String(revision))
        return {
          resource: update.resource,
          status: "rejected",
          revision: String(revision),
          application: "not_applicable",
          error: { code: "stale_revision" },
          fields: [],
        } satisfies ConfigurationCommit;
      if (update.document.kind !== "runtime_settings")
        throw new Error("unsupported fixture resource");
      if (update.document.value.audio.rio_volume > 1)
        return {
          resource: update.resource,
          status: "rejected",
          revision: String(revision),
          application: "not_applicable",
          error: { code: "invalid_request" },
          fields: [],
        } satisfies ConfigurationCommit;
      const changedXai =
        JSON.stringify(settings.xai) !==
        JSON.stringify(update.document.value.xai);
      settings = structuredClone(update.document.value);
      ++revision;
      return {
        resource: update.resource,
        status: "committed",
        revision: String(revision),
        application: "restart_required",
        error: null,
        fields: [
          {
            applied_revision: null,
            key: changedXai ? "xai.voice" : "dcs.auto_detect",
            application: "restart_required",
          },
        ],
      } satisfies ConfigurationCommit;
    }),
    applicationState: vi.fn(async () => []),
    credentialStatus: vi.fn(async () => {
      throw new Error("credentials unavailable");
    }),
    replaceCredential: vi.fn(),
    removeCredential: vi.fn(),
  };
  return {
    adapter,
    nonUi: () => {
      settings.audio.system_volume = 0.4;
      ++revision;
    },
    current: () => settings,
  };
}

export function previewFixture() {
  const f = fixture();
  let accept: (value: SettingsLease) => void = () => {};
  let status: LeaseStatusSnapshot = { revision: 0, leases: [] };
  const adapter: SettingsHostAdapter = {
    ...f.adapter,
    sessionId: "settings-session",
    openSession: vi.fn(),
    retireSettingsView: vi.fn(),
    closeSession: vi.fn(),
    settingsChoices: vi.fn(
      async (): Promise<SettingsChoices> => ({
        category: "capabilities",
        generation: "capabilities",
        supported_kinds: ["vr_preview", "vr_headset_demo"],
        admission_health: "available",
        entries: [],
      }),
    ),
    acquireTemporary: vi.fn(
      () =>
        new Promise<SettingsLease>((resolve) => {
          accept = resolve;
        }),
    ),
    readTemporary: vi.fn(async () => status),
    renewTemporary: vi.fn(),
    releaseTemporary: vi.fn(async () => {}),
  };
  return {
    ...f,
    adapter,
    acknowledge: (lease: SettingsLease) => accept(lease),
    updateStatus: (next: LeaseStatusSnapshot) => {
      status = next;
    },
  };
}

import { emit } from "@tauri-apps/api/event";
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import type { Settings } from "../src/contracts/Settings";
import type { SettingsOutcome } from "../src/contracts/SettingsOutcome";

const zone = {
  enabled: true,
  anchor: "bottom-center",
  max_stack: 1,
  dismiss_ms: 5000,
  width_m: 1,
  depth_m: 0.2,
  slice_count: 8,
};
const sidebarSettings: Settings = {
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

/** Presentation-only, disconnected runtime. Never models native execution. */
export function installBrowserState(
  reportUnexpected: (command: string) => Promise<void>,
) {
  let settingsView: { generation: number; session: string } | undefined;
  let savedPrompts: unknown = { user_profile: "", ai_persona: "" };
  let revision = 1;
  let general: unknown = {
    user_profile: "",
    ai_persona: "",
    response_detail: "brief",
  };
  // Opt-in navigation scenario: every required hydration read is held until
  // the test has selected Telemetry and chosen the manual expansion state.
  const sidebarScenario = new URLSearchParams(location.search).has(
    "sidebar-hydration",
  );
  let releaseHydration!: () => void;
  const hydrationReady = new Promise<void>((resolve) => {
    releaseHydration = resolve;
  });
  const disconnected = { connected: false, stale: false, epoch: 1 };
  const connectivity = {
    dcs_bios: disconnected,
    vaicom_state: disconnected,
    vaicom_events: disconnected,
    dcs_lua: disconnected,
    rio: disconnected,
  };
  const hydration = {
    get_core_state: {
      version: "1.0",
      revision: 1,
      status: connectivity,
      bios: {},
      lua: {},
      snapshot: { phase: "Startup", phase_confidence: 0 },
      derived: {
        power_state: "unknown",
        phase: "Startup",
        phase_confidence: 0,
      },
    },
    get_connectivity: connectivity,
    get_process_status: [],
    get_rio_preferences: null,
    get_comms: { mission: {}, player: {}, radios: [], recipients: {} },
    get_flight_context: {
      phase: "Startup",
      phase_confidence: 0,
      power_state: "unknown",
      altitude_ft: null,
      ias_kts: null,
      aircraft_type: null,
    },
    get_ptt_state: {
      active_channel: null,
      bindings: {},
      is_listening: false,
      listening_channel: null,
    },
  };
  const hydrationReads = new Set<string>();
  Object.assign(window, {
    __KIKI_SIDEBAR_SCENARIO__: {
      hydrationReads,
      releaseHydration,
      updateHealth: () =>
        emit("connectivity-changed", {
          ...connectivity,
          rio: { ...disconnected, connected: true },
        }),
      updateWorld: () =>
        emit("world-model-changed", {
          ...hydration.get_core_state,
          revision: 2,
          snapshot: { phase: "Flight", phase_confidence: 1 },
        }),
    },
  });
  mockWindows("main");
  mockIPC(
    async (command, args) => {
      if (sidebarScenario && Object.hasOwn(hydration, command)) {
        hydrationReads.add(command);
        return hydrationReady.then(
          () => hydration[command as keyof typeof hydration],
        );
      }
      switch (command) {
        case "stop_ptt_listening":
          return undefined;
        case "get_integration_activity":
          return null;
        case "get_bootstrap":
          return {
            current_mode: "local_runtime",
            pending_restart_mode: null,
            restart_required: false,
            error: null,
            config_path: "browser-fixture/config/desktop-client.json",
          };
        case "plugin:window|is_visible":
          return true;
        case "get_settings_presentation_visibility":
          return { visible: true, revision: 0 };
        case "open_settings_session": {
          const { viewGeneration } = args as { viewGeneration: number };
          settingsView = {
            generation: viewGeneration,
            session: `browser-settings-${viewGeneration}`,
          };
          return {
            session_id: settingsView.session,
            temporary: "unsupported",
          };
        }
        case "retire_settings_view":
          if (
            settingsView?.generation ===
            (args as { viewGeneration: number }).viewGeneration
          ) {
            settingsView = undefined;
          }
          return undefined;
        case "close_settings_session":
          if (settingsView?.session === (args as { session: string }).session) {
            settingsView = undefined;
          }
          return undefined;
        case "general_settings_target":
          return { rio: "preview", connection: "local" };
        case "general_settings_request": {
          const { update } = args as {
            update?: { expected_revision: string; settings: unknown };
          };
          if (update) {
            if (update.expected_revision !== String(revision))
              return { result: "conflict" };
            general = structuredClone(update.settings);
            revision++;
          }
          return {
            result: "ok",
            settings: general,
            revision: String(revision),
          };
        }
        case "conversation_prompt_settings": {
          const { session, update } = args as {
            session?: string;
            update?: unknown;
          };
          if (!settingsView || session !== settingsView.session) {
            throw new Error("Unknown browser prompt settings session");
          }
          if (update !== undefined) savedPrompts = structuredClone(update);
          return savedPrompts;
        }
        case "settings_action": {
          const request = (
            args as { action?: { action?: string; category?: string } }
          ).action;
          const action = request?.action;
          if (sidebarScenario && action === "read") {
            const resource = (
              args as { action: { resource: { resource: string } } }
            ).action.resource;
            if (resource.resource === "runtime_settings") {
              return {
                result: "read",
                value: {
                  resource,
                  revision: "sidebar-draft",
                  defaults: false,
                  document: {
                    kind: "runtime_settings",
                    value: structuredClone(sidebarSettings),
                  },
                },
              };
            }
          }
          if (sidebarScenario && action === "application_state") {
            return { result: "application_state", value: [] };
          }
          if (action === "choices" && request?.category === "capabilities") {
            return {
              result: "choices",
              value: {
                category: "capabilities",
                generation: "browser-fixture",
                supported_kinds: [],
                admission_health: "available",
                entries: [],
              },
            } satisfies SettingsOutcome;
          }
          if (
            action === "read" ||
            action === "credential_status" ||
            (action === "choices" &&
              (request?.category === "audio_input" ||
                request?.category === "audio_output" ||
                request?.category === "gamepad" ||
                request?.category === "voice_sample"))
          ) {
            throw new Error(
              "Browser fixture: settings unavailable while disconnected",
            );
          }
          await reportUnexpected(`${command}:${action}`);
          throw new Error("Unmodeled browser settings action");
        }
        case "plugin:app|version":
          return "0.1.0";
        case "get_app_mode":
          return "dev";
        case "get_rio_preferences":
          return null;
        case "get_input_devices":
        case "get_output_devices":
        case "get_process_status":
        case "get_all_config_keys":
        case "get_available_aircraft":
        case "get_aircraft_tx_slots":
        case "get_ptt_slot_info":
        case "get_session_events":
          return [];
        case "get_ptt_state":
          return {
            active_channel: null,
            bindings: {},
            is_listening: false,
            listening_channel: null,
          };
        case "get_settings":
          return {
            dcs: {
              install_path: null,
              saved_games_path: null,
              auto_detect: false,
            },
            services: { auto_start: false, start_on_boot: false },
            audio: {
              input_device: null,
              output_device: null,
              input_volume: 1,
              output_volume: 1,
              rio_volume: 1,
              sfx_volume: 1,
              system_volume: 1,
            },
            xai: {},
            ptt: {},
          };
        case "get_audio_input_level":
          return 0;
        case "get_audio_capture_status":
          return { is_running: false, is_ptt_active: false, device_name: null };
        case "get_core_state":
        case "get_connectivity":
        case "get_comms":
        case "get_flight_context":
        case "get_vr_health":
        case "get_audio_status":
        case "get_aircraft_ptt_bindings":
          throw new Error(
            `Browser fixture: ${command} unavailable while disconnected`,
          );
        default:
          await reportUnexpected(command);
          throw new Error(`Unmodeled browser fixture command: ${command}`);
      }
    },
    { shouldMockEvents: true },
  );
  Object.assign(window, { __KIKI_E2E_INSTALLED__: true });
}

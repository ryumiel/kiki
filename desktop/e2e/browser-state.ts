import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import type { SettingsOutcome } from "../src/contracts/SettingsOutcome";

/** Presentation-only, disconnected runtime. Never models native execution. */
export function installBrowserState() {
  const unexpected: string[] = [];
  Object.assign(window, { __KIKI_E2E_UNEXPECTED_COMMANDS__: unexpected });
  mockWindows("main");
  mockIPC(
    (command, args) => {
      switch (command) {
        case "stop_ptt_listening":
          return undefined;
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
        case "open_settings_session":
          return {
            session_id: "browser-settings",
            temporary: "unsupported",
          };
        case "retire_settings_view":
          return undefined;
        case "settings_action": {
          const request = (
            args as { action?: { action?: string; category?: string } }
          ).action;
          const action = request?.action;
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
          unexpected.push(`${command}:${action}`);
          throw new Error("Unmodeled browser settings action");
        }
        case "plugin:app|version":
          return "0.1.0";
        case "get_app_mode":
          return "dev";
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
          unexpected.push(command);
          throw new Error(`Unmodeled browser fixture command: ${command}`);
      }
    },
    { shouldMockEvents: true },
  );
}

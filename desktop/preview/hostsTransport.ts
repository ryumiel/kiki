import { emit } from "@tauri-apps/api/event";
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import type { LeaseStatus } from "../src/contracts/LeaseStatus";
import type { SettingsAction } from "../src/contracts/SettingsAction";
import type { SettingsOutcome } from "../src/contracts/SettingsOutcome";
import {
  deferred,
  runtimeSettingsFake,
} from "../test-support/runtimeSettingsFake";
import {
  choices,
  type HostScenarioId,
  hostScenarioIds,
  playbackStatus,
  resourceRead,
} from "./hostScenarios";
import { commit } from "./scenarios";

export function installSettingsHostScenario() {
  const params = new URLSearchParams(location.search);
  const scenario = params.get("scenario") ?? "healthy";
  if (!hostScenarioIds.includes(scenario as HostScenarioId))
    throw new Error("Unknown settings host scenario");
  const host = params.get("host") ?? "integration";
  if (!["integration", "frontend", "windows"].includes(host))
    throw new Error("Unknown settings host");
  // Platform declaration is explicit fixture input, never a browser OS claim.
  Object.defineProperty(navigator, "platform", {
    value: host === "frontend" ? "MacIntel" : "Win32",
  });
  const calls: { command: string; args: unknown }[] = [];
  const unexpected: string[] = [];
  const sessions = new Map<string, ReturnType<typeof runtimeSettingsFake>>();
  const retired: number[] = [];
  const heldReads: (() => void)[] = [];
  type Operation = {
    status: LeaseStatus;
    acquire: ReturnType<typeof deferred<SettingsOutcome>>;
    release: ReturnType<typeof deferred<SettingsOutcome>>;
  };
  let controlledOperation: Operation | null = null;
  let statusRevision = 0;
  let visibilityRevision = 0;
  let target = "target-A";
  let sessionSerial = 0;
  const acquired = (status: LeaseStatus) =>
    ({
      result: "lease",
      value: {
        lease_id: status.lease_id,
        acquire_request_id: status.acquire_request_id,
        admission: "accepted",
        kind: "sample_playback",
        remaining_ms: 10000,
        maximum_remaining_ms: 10000,
      },
    }) satisfies SettingsOutcome;

  function createSession() {
    const fake = runtimeSettingsFake();
    const boundTarget = target;
    let operation: Operation | null = null;
    fake.script("read", async ({ resource }) => {
      if (scenario === "partial" && resource.resource === "runtime_environment")
        throw {
          code: "unavailable",
          message: "Scenario environment unavailable",
        };
      const value = resourceRead(resource, boundTarget);
      if (
        scenario === "late-read" &&
        resource.resource === "runtime_environment"
      ) {
        const reply = deferred<SettingsOutcome>();
        heldReads.push(() => reply.resolve({ result: "read", value }));
        return reply.promise;
      }
      return { result: "read", value };
    });
    fake.script("application_state", async ({ resource, revision }) => ({
      result: "application_state",
      value:
        scenario === "mixed" && resource?.resource === "runtime_settings"
          ? [{ ...commit(true), revision }]
          : [],
    }));
    fake.script("update", async ({ update }) => {
      if (update.resource.resource === "aircraft_bindings") {
        if (
          update.resource.resource_key !== "F-14" ||
          update.expected_revision !== `${boundTarget}-1` ||
          update.document.kind !== "aircraft_bindings" ||
          Object.keys(update.document.value).join() !== "TX1"
        )
          throw new Error("Unplanned aircraft update");
        return {
          result: "commit",
          value: {
            resource: update.resource,
            status: "committed",
            revision: "preview-2",
            // This fixture models no active aircraft context.
            application: "not_applicable",
            error: null,
            fields: [
              {
                key: "bindings.TX1",
                application: "not_applicable",
                applied_revision: null,
              },
            ],
          },
        };
      }
      return {
        result: "commit",
        value: { ...commit(scenario === "mixed"), resource: update.resource },
      };
    });
    fake.script("credential_status", async ({ key }) => ({
      result: "credential_status",
      value: {
        key,
        configured: false,
        available: true,
        revision: "credential-1",
      },
    }));
    fake.script("choices", async ({ category }) => ({
      result: "choices",
      value: choices(category, scenario !== "unsupported"),
    }));
    fake.script("acquire", async ({ acquire_request_id, parameters }) => {
      if (parameters.kind !== "sample_playback")
        throw new Error("Unplanned temporary kind");
      operation = {
        status: playbackStatus(acquire_request_id),
        acquire: deferred<SettingsOutcome>(),
        release: deferred<SettingsOutcome>(),
      };
      controlledOperation = operation;
      return operation.acquire.promise;
    });
    fake.script("lease_read", async () => ({
      result: "lease_status",
      value: {
        revision: ++statusRevision,
        leases: operation ? [structuredClone(operation.status)] : [],
      },
    }));
    fake.script("release", async ({ lease_id }) => {
      if (!operation || lease_id !== operation.status.lease_id)
        throw new Error("Unplanned lease release");
      return operation.release.promise;
    });
    return fake;
  }
  const fixture = {
    calls,
    unexpected,
    retired,
    releaseReads() {
      for (const resolve of heldReads.splice(0)) resolve();
    },
    acceptAcquire() {
      if (!controlledOperation) throw new Error("No pending admission");
      controlledOperation.acquire.resolve(acquired(controlledOperation.status));
    },
    acknowledgeRelease() {
      if (!controlledOperation) throw new Error("No revocation");
      controlledOperation.release.resolve({ result: "released" });
    },
    setStatus(patch: Partial<LeaseStatus>) {
      if (!controlledOperation) throw new Error("No operation");
      Object.assign(controlledOperation.status, patch);
    },
    async visibility(visible: boolean) {
      await emit("settings-presentation-visibility", {
        visible,
        revision: ++visibilityRevision,
      });
    },
    verify() {
      for (const fake of sessions.values()) fake.assertConsumed();
      return unexpected;
    },
  };
  Object.assign(window, { __KIKI_SETTINGS_HOST__: fixture });
  mockWindows("main");
  mockIPC(
    async (command, rawArgs) => {
      const args = (rawArgs ?? {}) as Record<string, unknown>;
      calls.push({ command, args: structuredClone(args) });
      switch (command) {
        case "get_bootstrap":
          return {
            current_mode:
              host === "integration" ? "local_runtime" : "rio_client",
            pending_restart_mode: null,
            restart_required: false,
            error: null,
            config_path:
              host === "integration"
                ? "fixture/settings.json"
                : "fixture/frontend.json",
          };
        case "get_frontend_selection":
          return { last_view: host === "frontend" ? "native" : "observation" };
        case "save_frontend_view":
        case "close_frontend_settings":
        case "stop_frontend_dcs":
        case "unsubscribe_native_state":
          return;
        case "subscribe_native_state":
          throw new Error(
            "Scenario: native conversation observation unavailable",
          );
        case "observe_frontend_dcs":
          return { target_id: target };
        case "get_settings_presentation_visibility":
          return { visible: true, revision: visibilityRevision };
        case "open_frontend_settings":
          return `${target}-presentation-${args.viewGeneration}`;
        case "open_settings_session": {
          const id = `${target}-session-${++sessionSerial}`;
          sessions.set(id, createSession());
          return { session_id: id, temporary: "supported" };
        }
        case "retire_settings_view":
          retired.push(Number(args.viewGeneration));
          return;
        case "close_settings_session":
          return;
        case "wait_settings_disconnect":
          return new Promise(() => {});
        case "select_local_integration_target":
          target = "target-B";
          return { selected: true, changed: true };
        case "settings_action": {
          const fake = sessions.get(String(args.session));
          if (!fake) throw new Error("Unknown scenario session");
          return fake.handle(args.action as SettingsAction);
        }
        // Read-only runtime shell hydration; no services, sockets or hardware.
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
        case "stop_ptt_listening":
          return;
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
          throw new Error(`Scenario: ${command} unavailable`);
        default:
          unexpected.push(command);
          throw new Error(`Unplanned actual-host command: ${command}`);
      }
    },
    { shouldMockEvents: true },
  );
  return fixture;
}

export type SettingsHostFixture = ReturnType<
  typeof installSettingsHostScenario
>;

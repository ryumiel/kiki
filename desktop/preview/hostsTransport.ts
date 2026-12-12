import { emit } from "@tauri-apps/api/event";
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import type { ConfigurationCommit } from "../src/contracts/ConfigurationCommit";
import type { LeaseStatus } from "../src/contracts/LeaseStatus";
import type { SettingsAction } from "../src/contracts/SettingsAction";
import type { SettingsOutcome } from "../src/contracts/SettingsOutcome";
import type { SettingsRead } from "../src/contracts/SettingsRead";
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
  const sectioned =
    (params.get("host") ?? "integration") === "integration" &&
    params.get("layout") !== "shortcuts";
  const savedResources = new Map<string, SettingsRead>();
  const commits = new Map<string, ConfigurationCommit>();
  let saveRevision = 0;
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
  let frontendPresentation: string | undefined;
  let savedPrompts: unknown = { user_profile: "", ai_persona: "" };
  let revision = 1;
  let general: unknown = {
    user_profile: "",
    ai_persona: "",
    response_detail: "brief",
  };
  const acquired = (status: LeaseStatus) =>
    ({
      result: "lease",
      value: {
        lease_id: status.lease_id,
        acquire_request_id: status.acquire_request_id,
        admission: "accepted",
        kind: status.kind,
        remaining_ms: 10000,
        maximum_remaining_ms: 10000,
      },
    }) satisfies SettingsOutcome;

  function createSession() {
    const fake = runtimeSettingsFake();
    const boundTarget = target;
    let operation: Operation | null = null;
    let captured: LeaseStatus | null = null;
    fake.script("read", async ({ resource }) => {
      if (scenario === "partial" && resource.resource === "runtime_environment")
        throw {
          code: "unavailable",
          message: "Scenario environment unavailable",
        };
      const value =
        savedResources.get(JSON.stringify([boundTarget, resource])) ??
        resourceRead(resource, boundTarget, scenario);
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
        sectioned && revision
          ? Array.from(commits.values()).filter(
              (entry) => entry.revision === revision,
            )
          : scenario === "mixed" && resource?.resource === "runtime_settings"
            ? [{ ...commit(true), revision }]
            : [],
    }));
    fake.script("update", async ({ update }) => {
      if (sectioned) {
        const key = JSON.stringify([boundTarget, update.resource]);
        const previous =
          savedResources.get(key) ??
          resourceRead(update.resource, boundTarget, scenario);
        if (previous.revision !== update.expected_revision)
          throw new Error("Stale prototype revision");
        const revision = `saved-${++saveRevision}`;
        savedResources.set(key, {
          resource: update.resource,
          document: structuredClone(update.document),
          revision,
          defaults: false,
        });
        const value: ConfigurationCommit = {
          resource: update.resource,
          status: "committed",
          revision,
          application: "not_applicable",
          fields: [],
          error: null,
        };
        commits.set(revision, value);
        return { result: "commit", value };
      }
      if (update.resource.resource === "aircraft_bindings") {
        if (
          update.resource.resource_key !== "F-14" ||
          update.expected_revision !== `${boundTarget}-1` ||
          update.document.kind !== "aircraft_bindings" ||
          (scenario !== "binding-capture" &&
            Object.keys(update.document.value).join() !== "TX1")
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
            fields: Object.keys(update.document.value).map((slot) => ({
              key: `bindings.${slot}`,
              application: "not_applicable",
              applied_revision: null,
            })),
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
      value:
        scenario === "binding-capture" && category === "gamepad"
          ? {
              ...choices(category, true),
              supported_kinds: ["binding_listen"],
              entries: [
                {
                  id: "throttle",
                  label: "Demo throttle",
                  is_default: false,
                  availability: "available",
                },
              ],
            }
          : (scenario === "temporary" || scenario === "legacy-color") &&
              category === "capabilities"
            ? {
                ...choices(category, true),
                supported_kinds: [
                  "sample_playback",
                  "vr_preview",
                  "vr_headset_demo",
                ],
              }
            : choices(category, scenario !== "unsupported"),
    }));
    fake.script("acquire", async ({ acquire_request_id, parameters }) => {
      if (
        scenario === "binding-capture" &&
        parameters.kind === "binding_listen"
      ) {
        const { draft_id, aircraft_key, slot, expected_revision } =
          parameters.parameters;
        captured = {
          lease_id: `demo-${acquire_request_id}`,
          acquire_request_id,
          kind: "binding_listen",
          state: "retired",
          outcome: "succeeded",
          reason: null,
          cleanup: "confirmed",
          remaining_ms: 0,
          maximum_remaining_ms: 0,
          result: {
            draft_id,
            aircraft_key,
            slot,
            expected_revision,
            candidate: {
              display_name: "Button 18",
              button: {
                device_name: "Demo throttle",
                device_uuid: null,
                button_code: 18,
              },
            },
          },
        };
        return acquired(captured);
      }
      if (
        parameters.kind !== "sample_playback" &&
        !(
          (scenario === "temporary" || scenario === "legacy-color") &&
          (parameters.kind === "vr_preview" ||
            parameters.kind === "vr_headset_demo")
        )
      )
        throw new Error("Unplanned temporary kind");
      operation = {
        status: {
          ...playbackStatus(acquire_request_id),
          kind: parameters.kind,
        },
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
        leases: [operation?.status, captured]
          .filter((status): status is LeaseStatus => !!status)
          .map((status) => structuredClone(status)),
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
        case "get_integration_activity":
          return null;
        case "get_frontend_selection":
          return { last_view: host === "frontend" ? "native" : "observation" };
        case "close_frontend_settings":
          if (args.session === frontendPresentation)
            frontendPresentation = undefined;
          return;
        case "save_frontend_view":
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
          frontendPresentation = `${target}-presentation-${args.viewGeneration}`;
          return frontendPresentation;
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
          const { session } = args;
          if (
            typeof session !== "string" ||
            (host === "integration"
              ? !sessions.has(session)
              : session !== frontendPresentation)
          ) {
            throw new Error("Unknown scenario prompt settings session");
          }
          if (args.update !== undefined)
            savedPrompts = structuredClone(args.update);
          return savedPrompts;
        }
        case "open_settings_session": {
          if (host !== "integration")
            throw new Error("Integration settings are unavailable");
          const id = `${target}-session-${++sessionSerial}`;
          sessions.set(id, createSession());
          return { session_id: id, temporary: "supported" };
        }
        case "retire_settings_view":
          retired.push(Number(args.viewGeneration));
          return;
        case "close_settings_session":
          return;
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
        case "get_rio_preferences":
          return { provider: "grok", openai_auth_path: null };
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

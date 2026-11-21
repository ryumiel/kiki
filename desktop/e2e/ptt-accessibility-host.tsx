import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { useEffect } from "react";
import { createRoot } from "react-dom/client";
import type { NativeOwnedEffectRequest } from "../src/contracts/NativeOwnedEffectRequest";
import type { NativeStateIdentity } from "../src/contracts/NativeStateIdentity";
import type { ClientSnapshot } from "../src/core/deploymentApi";

// Loaded only by the focused browser test's intercepted entry. This exercises
// production ClientView/Ionic with mocked IPC, never native discovery or audio.
const calls: string[] = [];
const unexpected: string[] = [];
const snapshot: ClientSnapshot = {
  endpoint: "mock://ptt-accessibility",
  service_ready: true,
  authorized: true,
  provider_ready: false,
  input_ready: true,
  output_ready: true,
  core_ready: false,
  conversation_mode: "general",
  core_applicable: false,
  operation_active: false,
  operation_generation: 0,
  ptt_pressed: false,
  selected_input: null,
  selected_output: null,
  available_inputs: [],
  available_outputs: [],
  device_names: {},
  transcript: [],
  observed_actions: [],
  recovery: "Mock native observation; no audio execution.",
  restart_required: false,
};
let identity: NativeStateIdentity | undefined;
let revision = 0;
let tokenSequence = 0;
const reservations = new Map<string, "start" | "press">();
let pendingPress:
  | { resolve: () => void; reject: (error: Error) => void }
  | undefined;

function dirty() {
  if (identity)
    window.dispatchEvent(
      new CustomEvent("native-state-dirty", { detail: { identity } }),
    );
}

export const pttHarness = {
  calls,
  unexpected,
  providerReady(ready: boolean) {
    snapshot.provider_ready = ready;
    dirty();
  },
  settlePress(accepted: boolean) {
    if (!pendingPress) throw new Error("No pending press admission");
    const pending = pendingPress;
    pendingPress = undefined;
    if (accepted) {
      snapshot.ptt_pressed = true;
      dirty();
      pending.resolve();
    } else {
      pending.reject(new Error("Mock press rejected"));
    }
  },
};

export async function mountPttHost() {
  // Refuse accidental loading through an ordinary development URL, including
  // in a native webview. Only the browser test installs this marker.
  if (!(window as unknown as { __KIKI_PTT_TEST__?: boolean }).__KIKI_PTT_TEST__)
    throw new Error("PTT harness requires its focused browser test");
  mockWindows("main");
  mockIPC(
    async (command, args) => {
      if (
        args &&
        (Array.isArray(args) ||
          args instanceof ArrayBuffer ||
          args instanceof Uint8Array)
      )
        throw new Error("Unexpected binary PTT harness arguments");
      switch (command) {
        case "subscribe_native_state":
          if (identity) throw new Error("Duplicate observation subscription");
          identity = {
            target_id: "ptt-test",
            worker_instance_id: "mock-worker",
            rio_attachment_id: "mock-attachment",
            connection_id: "1:1",
            subscription_id: "1",
          };
          return { identity };
        case "read_native_state":
          if (!identity || args?.subscriptionId !== identity.subscription_id)
            throw new Error("Unexpected observation read");
          return { identity, revision: ++revision, snapshot: { ...snapshot } };
        case "unsubscribe_native_state":
          identity = undefined;
          return;
        case "get_audio_status":
          return { sequence: 0, status: "unsupported" };
        case "client_owned_effect": {
          const request = args?.request as NativeOwnedEffectRequest;
          if (request.action === "reserve") {
            const token = `effect-${++tokenSequence}`;
            reservations.set(token, request.effect);
            calls.push(`reserve:${request.effect}`);
            return { token };
          }
          const effect = reservations.get(request.token);
          if (!effect) throw new Error("Unknown owned-effect token");
          calls.push(`${request.action}:${effect}`);
          if (request.action === "begin") {
            if (effect === "start") {
              snapshot.operation_active = true;
              snapshot.operation_generation++;
              dirty();
              return null;
            }
            if (pendingPress) throw new Error("Duplicate press admission");
            return new Promise<void>((resolve, reject) => {
              pendingPress = { resolve, reject };
            });
          }
          reservations.delete(request.token);
          if (effect === "press") snapshot.ptt_pressed = false;
          dirty();
          return null;
        }
        default:
          unexpected.push(command);
          throw new Error(`Unmodeled PTT harness command: ${command}`);
      }
    },
    { shouldMockEvents: true },
  );
  Object.assign(window, { __KIKI_PTT_HARNESS__: pttHarness });
  // Install mocks before importing the real document-scoped observation owner.
  const { ClientView } = await import("../src/components/ClientView");
  const { nativeStateObservation } = await import(
    "../src/core/nativeStateObservation"
  );
  function Host() {
    useEffect(() => {
      nativeStateObservation.setEligible(true);
      return () => nativeStateObservation.setEligible(false);
    }, []);
    return (
      <ClientView
        bootstrap={{
          current_mode: "rio_client",
          pending_restart_mode: null,
          restart_required: false,
          error: null,
          config_path: "ios-client-only",
        }}
        onBootstrap={() => {
          throw new Error("Unexpected bootstrap write");
        }}
        eligible
        surfaceVisible
        desktopFrontend={false}
        connection={{ pending: false, error: null }}
        onConnect={async () => {
          throw new Error("Unexpected connect");
        }}
        retryObservation={nativeStateObservation.retry}
        clearConnectError={() => {}}
      />
    );
  }
  const root = document.getElementById("root");
  if (!root) throw new Error("Missing PTT harness root");
  createRoot(root).render(<Host />);
}

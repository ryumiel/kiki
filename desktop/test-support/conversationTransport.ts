import { conversationScenario } from "../preview/conversationScenarios";
import type { NativeOwnedEffectRequest } from "../src/contracts/NativeOwnedEffectRequest";
import type { NativeStateIdentity } from "../src/contracts/NativeStateIdentity";

// This is an IPC replacement for the separate actual-host harness only.
let client = { ...conversationScenario("idle").client, provider_ready: false };
let identity: NativeStateIdentity | null = null;
let revision = 0,
  sequence = 0;
const effects = new Map<string, "start" | "press">();
const calls: string[] = [];
const subscribers = new Set<() => void>();
function changed() {
  for (const subscriber of subscribers) subscriber();
  if (identity)
    window.dispatchEvent(
      new CustomEvent("native-state-dirty", { detail: { identity } }),
    );
}
export const conversationTransport = {
  subscribe: (listener: () => void) => {
    subscribers.add(listener);
    return () => {
      subscribers.delete(listener);
    };
  },
  log: () => calls.join(" | "),
  providerReady: () => {
    client = { ...client, provider_ready: true };
    changed();
  },
};
export function getCurrentWebviewWindow() {
  return { label: "main" };
}
export function getCurrentWindow() {
  throw new Error("Desktop settings window access is outside this harness");
}
export class Channel<T> {
  onmessage: ((message: T) => void) | undefined;
}
export async function listen(event: string) {
  if (event !== "audio-status-changed")
    throw new Error(`Unexpected event ${event}`);
  return () => {};
}
export async function invoke<T>(
  command: string,
  args?: Record<string, unknown>,
): Promise<T> {
  let result: unknown;
  if (command === "subscribe_native_state") {
    if (identity) throw new Error("Duplicate observation subscription");
    const id = String(++sequence);
    identity = {
      target_id: "scenario",
      worker_instance_id: "worker",
      rio_attachment_id: "attachment",
      connection_id: `${id}:1`,
      subscription_id: id,
    };
    result = { identity };
  } else if (command === "read_native_state") {
    if (!identity || args?.subscriptionId !== identity.subscription_id)
      throw new Error("Stale read identity");
    result = {
      identity,
      revision: ++revision,
      snapshot: structuredClone(client),
    };
  } else if (command === "unsubscribe_native_state") {
    if (!identity || args?.subscriptionId !== identity.subscription_id)
      throw new Error("Stale unsubscribe identity");
    identity = null;
  } else if (command === "get_audio_status") {
    result = { sequence: 0, status: "unsupported" };
  } else if (command === "client_owned_effect") {
    const request = args?.request as NativeOwnedEffectRequest;
    if (request.action === "reserve") {
      const token = `reservation-${++sequence}`;
      effects.set(token, request.effect);
      calls.push(`reserve:${request.effect}`);
      result = { token };
    } else {
      const kind = effects.get(request.token);
      if (!kind) throw new Error("Unknown reservation");
      calls.push(`${request.action}:${kind}`);
      if (request.action === "begin") {
        if (kind === "start")
          client = {
            ...client,
            operation_active: true,
            operation_generation: client.operation_generation + 1,
          };
        else client = { ...client, ptt_pressed: true };
      } else {
        effects.delete(request.token);
        if (kind === "press") client = { ...client, ptt_pressed: false };
      }
    }
    changed();
  } else if (command === "client_end") {
    calls.push("end");
    client = { ...client, operation_active: false, ptt_pressed: false };
    changed();
    result = structuredClone(client);
  } else throw new Error(`Unexpected harness IPC ${command}`);
  return result as T;
}

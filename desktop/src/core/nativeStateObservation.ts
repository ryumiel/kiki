import { listen } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import type { NativeStateEnvelope } from "../contracts/NativeStateEnvelope";
import type { NativeStateIdentity } from "../contracts/NativeStateIdentity";
import type { NativeStateInvalidation } from "../contracts/NativeStateInvalidation";
import type { NativeStateSubscription } from "../contracts/NativeStateSubscription";
import {
  nativeClientStore,
  sameNativeSource,
} from "../stores/nativeClientStore";
import { CommandError, invokeCommand } from "./invoke";

type RemoveListener = () => void | Promise<void>;
export interface NativeObservationTransport {
  listen: (
    receive: (hint: NativeStateIdentity) => void,
  ) => Promise<RemoveListener>;
  subscribe: () => Promise<NativeStateSubscription>;
  read: (subscriptionId: string) => Promise<NativeStateEnvelope>;
  unsubscribe: (subscriptionId: string) => Promise<void>;
}

const START_TIMEOUT = 5_000;
const READ_TIMEOUT = 10_000;
const REFRESH_INTERVAL = 250;
const MAX_REFRESHES = 3;

function delay(ms: number, signal: AbortSignal) {
  if (signal.aborted) return Promise.resolve();
  return new Promise<void>((resolve) => {
    const complete = () => {
      clearTimeout(timer);
      signal.removeEventListener("abort", complete);
      resolve();
    };
    const timer = setTimeout(complete, ms);
    signal.addEventListener("abort", complete, { once: true });
  });
}

function readUntilRetired<T>(read: Promise<T>, signal: AbortSignal) {
  let retire: (() => void) | undefined;
  const retired = new Promise<undefined>((resolve) => {
    retire = () => resolve(undefined);
    if (signal.aborted) retire();
    else signal.addEventListener("abort", retire, { once: true });
  });
  // Unsubscribe serializes with native reads. This retires only the UI's wait
  // for an IPC reply, which may arrive after its subscription has been removed.
  return Promise.race([read, retired]).finally(() => {
    if (retire) signal.removeEventListener("abort", retire);
  });
}

export function createNativeStateObservation(
  transport: NativeObservationTransport,
  store: Pick<typeof nativeClientStore, "clear" | "pause" | "publish">,
) {
  let eligible = false;
  let connecting = false;
  let cleanupFailed = false;
  let needsRetry = false;
  let replacements = 0;
  let lastReplacement = -Infinity;
  let active: AbortController | undefined;
  let requestRead: (() => void) | undefined;
  let afterRead:
    | ((snapshot: NativeStateEnvelope["snapshot"]) => void)
    | undefined;

  function stop() {
    active?.abort();
  }

  function fail(message: string) {
    needsRetry = true;
    store.clear(message);
    stop();
  }

  function start() {
    if (!eligible || connecting || cleanupFailed || needsRetry || active)
      return;
    const lifetime = new AbortController();
    const { signal } = lifetime;
    active = lifetime;
    void observe(signal).finally(() => {
      active = undefined;
      start();
    });
  }

  async function observe(signal: AbortSignal) {
    let remove: RemoveListener | undefined;
    let identity: NativeStateIdentity | undefined;
    let earlyHint: NativeStateIdentity | undefined;
    let wake: (() => void) | undefined;
    let dirty = true;
    let refreshes = 0;
    let lastRead = -Infinity;
    let hydrated = false;
    let deadline = setTimeout(
      () => fail("Native state observation timed out"),
      START_TIMEOUT,
    );

    function replaced() {
      const now = performance.now();
      if (now - lastReplacement > START_TIMEOUT) replacements = 0;
      lastReplacement = now;
      if (++replacements > MAX_REFRESHES) {
        fail("Native state source keeps changing");
      } else {
        store.clear();
        stop();
      }
    }

    requestRead = () => {
      dirty = true;
      wake?.();
    };

    function invalidate(hint: NativeStateIdentity) {
      if (signal.aborted) return;
      if (!identity) {
        earlyHint = hint;
        return;
      }
      if (hint.subscription_id !== identity.subscription_id) return;
      if (!sameNativeSource(hint, identity)) {
        replaced();
        return;
      }
      dirty = true;
      wake?.();
    }

    try {
      remove = await transport.listen(invalidate);
      if (signal.aborted) return;
      ({ identity } = await transport.subscribe());
      if (earlyHint) invalidate(earlyHint);
      while (!signal.aborted) {
        if (!dirty) {
          refreshes = 0;
          await new Promise<void>((resolve) => {
            wake = () => resolve();
            signal.addEventListener("abort", wake, { once: true });
          }).finally(() => {
            if (wake) signal.removeEventListener("abort", wake);
            wake = undefined;
          });
          continue;
        }
        if (refreshes >= MAX_REFRESHES) {
          fail("Native state keeps changing during refresh");
          break;
        }
        const wait = REFRESH_INTERVAL - (performance.now() - lastRead);
        if (wait > 0) await delay(wait, signal);
        if (signal.aborted) break;
        lastRead = performance.now();
        dirty = false;
        if (hydrated) {
          refreshes++;
          deadline = setTimeout(
            () => fail("Native state read timed out"),
            READ_TIMEOUT,
          );
        }
        const onRead = afterRead;
        let envelope: NativeStateEnvelope | undefined;
        try {
          envelope = await readUntilRetired(
            transport.read(identity.subscription_id),
            signal,
          );
        } catch (error) {
          // For this command, client_unavailable means the subscription can
          // no longer be read. Readmit it under the replacement bound.
          if (
            !signal.aborted &&
            error instanceof CommandError &&
            error.code === "client_unavailable"
          ) {
            replaced();
            break;
          }
          throw error;
        }
        if (!envelope || signal.aborted) break;
        clearTimeout(deadline);
        if (!sameNativeSource(envelope.identity, identity)) {
          replaced();
          break;
        }
        hydrated = true;
        store.publish(envelope);
        if (onRead && afterRead === onRead) {
          afterRead = undefined;
          onRead(envelope.snapshot);
        }
      }
    } catch (error) {
      if (!signal.aborted) {
        const message = error instanceof Error ? error.message : String(error);
        fail(`Native state observation unavailable: ${message}`);
      }
    } finally {
      requestRead = undefined;
      clearTimeout(deadline);
      const cleanupDeadline = setTimeout(
        () => fail("Native state observation cleanup timed out"),
        START_TIMEOUT,
      );
      const results = await Promise.allSettled([
        Promise.resolve().then(
          () => identity && transport.unsubscribe(identity.subscription_id),
        ),
        Promise.resolve().then(() => remove?.()),
      ]);
      clearTimeout(cleanupDeadline);
      if (results.some((result) => result.status === "rejected")) {
        cleanupFailed = true;
        fail(
          "Native state observation could not remove its subscription. Restart Kiki.",
        );
      }
    }
  }

  function retry() {
    if (cleanupFailed || (active && !active.signal.aborted)) return;
    needsRetry = false;
    replacements = 0;
    start();
  }

  return {
    setEligible(next: boolean) {
      if (eligible === next) return;
      eligible = next;
      if (next) {
        retry();
      } else {
        stop();
        if (!cleanupFailed) store.pause();
      }
    },
    retry,
    refresh(onRead: NonNullable<typeof afterRead>) {
      afterRead = onRead;
      requestRead?.();
      return () => {
        if (afterRead === onRead) afterRead = undefined;
      };
    },
    beginConnect() {
      if (connecting) return null;
      connecting = true;
      stop();
      if (!cleanupFailed) store.pause();
      return () => {
        connecting = false;
        retry();
      };
    },
  };
}

export const nativeStateObservation = createNativeStateObservation(
  {
    listen: (receive) =>
      listen<NativeStateInvalidation>(
        "native-state-dirty",
        (event) => receive(event.payload.identity),
        { target: getCurrentWebviewWindow().label },
      ),
    subscribe: () => invokeCommand("subscribe_native_state"),
    read: (subscriptionId) =>
      invokeCommand("read_native_state", { subscriptionId }),
    unsubscribe: (subscriptionId) =>
      invokeCommand("unsubscribe_native_state", { subscriptionId }),
  },
  nativeClientStore,
);

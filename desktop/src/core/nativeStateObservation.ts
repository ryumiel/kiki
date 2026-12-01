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
  options: {
    createAttempt?: () => NativeObservationTransport;
    isParked?: () => boolean;
  } = {},
) {
  let eligible = false;
  let connecting = false;
  let cleanupFailed = false;
  let recovery: { message: string; queued: boolean } | undefined;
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
    recovery = { message, queued: recovery?.queued ?? false };
    stop();
    store.clear(message);
  }

  function start() {
    if (
      !eligible ||
      connecting ||
      cleanupFailed ||
      (recovery && !recovery.queued) ||
      active ||
      options.isParked?.()
    )
      return;
    const lifetime = new AbortController();
    const { signal } = lifetime;
    active = lifetime;
    if (recovery) {
      recovery = undefined;
      store.clear();
    }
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

    let attempt: NativeObservationTransport | undefined;
    try {
      attempt = options.createAttempt?.() ?? transport;
      remove = await attempt.listen(invalidate);
      if (signal.aborted) return;
      ({ identity } = await attempt.subscribe());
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
            attempt.read(identity.subscription_id),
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
        // A matching snapshot completes the handoff. Bound retries only
        // while the observation cannot establish a current source.
        if (!hydrated) replacements = 0;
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
          () => identity && attempt?.unsubscribe(identity.subscription_id),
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

  function canRequestAttempt() {
    return (
      eligible &&
      !connecting &&
      !cleanupFailed &&
      !options.isParked?.() &&
      (!active || active.signal.aborted)
    );
  }

  function retry() {
    if (!canRequestAttempt()) return;
    if (recovery && !recovery.queued) {
      recovery.queued = true;
      // Keep the failure visible while the previous attempt owns cleanup.
      if (active) store.clear(recovery.message);
    }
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
    canRetry: () => !!recovery && !recovery.queued && canRequestAttempt(),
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

const DOCUMENT_ID = "__KIKI_NATIVE_STATE_DOCUMENT_ID__";
type DocumentWindow = Window & {
  readonly __KIKI_NATIVE_STATE_DOCUMENT_ID__?: string;
};

export function createDocumentLifecycle(
  target: EventTarget,
  reload: () => void,
) {
  let parked = false;
  let reloading = false;
  target.addEventListener("pagehide", (event) => {
    if ((event as PageTransitionEvent).persisted) parked = true;
  });
  target.addEventListener("pageshow", (event) => {
    if ((event as PageTransitionEvent).persisted && parked && !reloading) {
      reloading = true;
      reload();
    }
  });
  return { isParked: () => parked };
}

// The getter and its lifecycle closure survive module replacement in this realm.
function initializeDocumentIdentity() {
  const main = window as DocumentWindow;
  if (window !== window.top) return;
  try {
    if (getCurrentWebviewWindow().label !== "main") return;
  } catch {
    return;
  }
  if (Object.getOwnPropertyDescriptor(main, DOCUMENT_ID)) return;
  let id: string | undefined;
  try {
    const bytes = crypto.getRandomValues(new Uint8Array(16));
    id = Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join(
      "",
    );
  } catch {
    // Admission reports the existing unavailable state when randomness is unavailable.
  }
  const lifecycle = createDocumentLifecycle(window, () =>
    window.location.reload(),
  );
  const getter = Object.assign(() => (lifecycle.isParked() ? undefined : id), {
    isParked: lifecycle.isParked,
  });
  Object.defineProperty(main, DOCUMENT_ID, {
    get: getter,
    configurable: false,
    enumerable: false,
  });
}

initializeDocumentIdentity();
type DocumentGetter = (() => string | undefined) & {
  isParked?: () => boolean;
  owner?: {
    observation: ReturnType<typeof createNativeStateObservation>;
    projection: typeof nativeClientStore;
  };
};
export const currentNativeDocumentId = () =>
  (window as DocumentWindow)[DOCUMENT_ID];

const documentGetter = Object.getOwnPropertyDescriptor(window, DOCUMENT_ID)
  ?.get as DocumentGetter | undefined;
const isDocumentParked = () => documentGetter?.isParked?.() ?? false;
const unavailableTransport: NativeObservationTransport = {
  listen: async () => {
    throw new Error("Native document identity unavailable");
  },
  subscribe: async () => {
    throw new Error("Native document identity unavailable");
  },
  read: async () => {
    throw new Error("Native document identity unavailable");
  },
  unsubscribe: async () => {},
};

function createDocumentObservation() {
  const observation = createNativeStateObservation(
    unavailableTransport,
    nativeClientStore,
    {
      isParked: isDocumentParked,
      createAttempt: () => {
        const documentId = currentNativeDocumentId();
        if (!documentId || !/^[0-9a-f]{32}$/.test(documentId)) {
          throw new Error("Native document identity unavailable");
        }
        return {
          listen: async (receive) => {
            const handler = (event: Event) => {
              if ((window as DocumentWindow)[DOCUMENT_ID] !== documentId)
                return;
              receive(
                (event as CustomEvent<NativeStateInvalidation>).detail.identity,
              );
            };
            window.addEventListener("native-state-dirty", handler);
            return () =>
              window.removeEventListener("native-state-dirty", handler);
          },
          subscribe: () =>
            invokeCommand("subscribe_native_state", { documentId }),
          read: (subscriptionId) =>
            invokeCommand("read_native_state", { documentId, subscriptionId }),
          unsubscribe: (subscriptionId) =>
            invokeCommand("unsubscribe_native_state", {
              documentId,
              subscriptionId,
            }),
        };
      },
    },
  );
  return { observation, projection: nativeClientStore };
}

// The document getter owns the coordinator as well as the nonce. Module
// re-evaluation must join an in-flight cleanup instead of admitting a rival.
const owner = documentGetter?.owner ?? createDocumentObservation();
export const nativeStateObservation = owner.observation;
export const nativeClientProjection = owner.projection;
if (documentGetter && !documentGetter.owner) {
  Object.defineProperty(documentGetter, "owner", {
    value: owner,
  });
  window.addEventListener("pagehide", (event) => {
    if (event.persisted) nativeStateObservation.setEligible(false);
  });
}

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ClientSnapshot } from "../contracts/ClientSnapshot";
import type { NativeStateIdentity } from "../contracts/NativeStateIdentity";
import { normalizeCommandError } from "../core/invoke";
import {
  createDocumentLifecycle,
  createNativeStateObservation,
} from "../core/nativeStateObservation";
import { createNativeClientStore } from "../stores/nativeClientStore";

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<T>((ok, fail) => {
    resolve = ok;
    reject = fail;
  });
  return { promise, resolve, reject };
}

const identity: NativeStateIdentity = {
  target_id: "target",
  worker_instance_id: "worker",
  rio_attachment_id: "attachment",
  connection_id: "sub",
  subscription_id: "sub",
};

const envelope = (revision: number, source = identity) => ({
  identity: source,
  revision,
  snapshot: {} as ClientSnapshot,
});

function fixture() {
  let receive: (identity: NativeStateIdentity) => void;
  const remove = vi.fn(async () => {});
  const transport = {
    listen: vi.fn(async (notify: (identity: NativeStateIdentity) => void) => {
      receive = notify;
      return remove;
    }),
    subscribe: vi.fn(async () => ({ identity })),
    read: vi.fn(async () => envelope(1)),
    unsubscribe: vi.fn(async (_id: string) => {}),
  };
  const store = createNativeClientStore();
  const observation = createNativeStateObservation(transport, store);
  return {
    observation,
    store,
    transport,
    remove,
    hint: (value = identity) => receive(value),
  };
}

describe("native state observation", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("registers before reading and coalesces invalidations during a read", async () => {
    const f = fixture();
    const admission = deferred<{ identity: NativeStateIdentity }>();
    const read = deferred<ReturnType<typeof envelope>>();
    f.transport.subscribe.mockReturnValueOnce(admission.promise);
    f.transport.read
      .mockReturnValueOnce(read.promise)
      .mockResolvedValue(envelope(2));
    f.observation.setEligible(true);
    await vi.advanceTimersByTimeAsync(0);
    expect(f.transport.listen).toHaveBeenCalledBefore(f.transport.subscribe);
    expect(f.transport.read).not.toHaveBeenCalled();
    f.hint();
    admission.resolve({ identity });
    await vi.advanceTimersByTimeAsync(0);
    expect(f.transport.read).toHaveBeenCalledTimes(1);
    f.hint();
    f.hint();
    read.resolve(envelope(1));
    await vi.advanceTimersByTimeAsync(250);
    expect(f.transport.read).toHaveBeenCalledTimes(2);
    expect(f.store.getState().envelope).toEqual(envelope(2));
    f.observation.setEligible(false);
    await vi.advanceTimersByTimeAsync(0);
  });

  it("starts a post-acknowledgement read even when the only hint was earlier", async () => {
    const f = fixture();
    const earlier = deferred<ReturnType<typeof envelope>>();
    f.transport.read
      .mockResolvedValueOnce(envelope(1))
      .mockReturnValueOnce(earlier.promise)
      .mockResolvedValueOnce(envelope(3));
    f.observation.setEligible(true);
    await vi.advanceTimersByTimeAsync(0);
    f.hint();
    await vi.advanceTimersByTimeAsync(250);
    expect(f.transport.read).toHaveBeenCalledTimes(2);

    const afterAcknowledgement = vi.fn();
    f.observation.refresh(afterAcknowledgement);
    earlier.resolve(envelope(2));
    await vi.advanceTimersByTimeAsync(0);
    expect(afterAcknowledgement).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(250);
    expect(f.transport.read).toHaveBeenCalledTimes(3);
    expect(afterAcknowledgement).toHaveBeenCalledOnce();
    expect(f.store.getState().envelope).toEqual(envelope(3));
    f.observation.setEligible(false);
    await vi.advanceTimersByTimeAsync(0);
  });

  it("discards a retired read and requires fresh admission", async () => {
    const f = fixture();
    const late = deferred<ReturnType<typeof envelope>>();
    const successor = {
      ...identity,
      worker_instance_id: "next",
      subscription_id: "next",
    };
    f.transport.read
      .mockReturnValueOnce(late.promise)
      .mockResolvedValue(envelope(0, successor));
    f.transport.subscribe
      .mockResolvedValueOnce({ identity })
      .mockResolvedValue({ identity: successor });
    f.observation.setEligible(true);
    await vi.advanceTimersByTimeAsync(0);
    f.hint({ ...identity, worker_instance_id: "next" });
    await vi.advanceTimersByTimeAsync(0);
    expect(f.transport.unsubscribe).toHaveBeenCalledWith("sub");
    expect(f.store.getState().envelope).toEqual(envelope(0, successor));
    late.resolve(envelope(99));
    await vi.advanceTimersByTimeAsync(0);
    expect(f.store.getState().envelope).toEqual(envelope(0, successor));
    f.observation.setEligible(false);
    await vi.advanceTimersByTimeAsync(0);
  });

  it("retires an unanswered read and lets Retry recover after its deadline", async () => {
    const f = fixture();
    const lost = deferred<ReturnType<typeof envelope>>();
    f.transport.read.mockReturnValueOnce(lost.promise);
    f.observation.setEligible(true);
    await vi.advanceTimersByTimeAsync(5_000);
    expect(f.store.getState().unavailable).toContain("timed out");
    expect(f.transport.unsubscribe).toHaveBeenCalledWith("sub");
    expect(f.remove).toHaveBeenCalledOnce();
    f.observation.retry();
    await vi.advanceTimersByTimeAsync(0);
    expect(f.store.getState().envelope).toEqual(envelope(1));
    lost.reject(new Error("reply arrives after retirement"));
    await vi.advanceTimersByTimeAsync(0);
    expect(f.store.getState().envelope).toEqual(envelope(1));
    f.observation.setEligible(false);
    await vi.advanceTimersByTimeAsync(0);
  });

  it.each([
    "open",
    "ineligible",
    "connecting",
  ])("keeps the cleanup timeout visible until Retry can start (%s)", async (admission) => {
    const f = fixture();
    const cleanup = deferred<void>();
    const successor = deferred<ReturnType<typeof envelope>>();
    f.transport.unsubscribe.mockReturnValueOnce(cleanup.promise);
    f.transport.read
      .mockRejectedValueOnce(new Error("Read failed"))
      .mockReturnValueOnce(successor.promise);

    f.observation.setEligible(true);
    await vi.advanceTimersByTimeAsync(5_000);
    const timeout = "Native state observation cleanup timed out";
    expect(f.store.getState().unavailable).toBe(timeout);
    expect(f.observation.canRetry()).toBe(true);
    f.observation.retry();
    expect(f.store.getState().unavailable).toBe(timeout);
    expect(f.observation.canRetry()).toBe(false);
    expect(f.transport.subscribe).toHaveBeenCalledTimes(1);

    if (admission === "ineligible") f.observation.setEligible(false);
    const settleConnect =
      admission === "connecting" ? f.observation.beginConnect() : null;
    cleanup.resolve();
    await vi.advanceTimersByTimeAsync(0);
    if (admission !== "open") {
      expect(f.transport.subscribe).toHaveBeenCalledTimes(1);
      expect(f.store.getState().unavailable).toBe(timeout);
      if (admission === "ineligible") f.observation.setEligible(true);
      else settleConnect?.();
      await vi.advanceTimersByTimeAsync(0);
    }
    expect(f.transport.subscribe).toHaveBeenCalledTimes(2);
    expect(f.store.getState().unavailable).toBeNull();
    expect(f.observation.canRetry()).toBe(false);
    successor.resolve(envelope(2));
    await vi.advanceTimersByTimeAsync(0);
    expect(f.store.getState().envelope).toEqual(envelope(2));
    f.observation.setEligible(false);
    await vi.advanceTimersByTimeAsync(0);
  });

  it("readmits an unavailable native subscription using its typed rejection", async () => {
    const f = fixture();
    f.transport.read.mockRejectedValueOnce(
      normalizeCommandError({
        kind: "state",
        code: "client_unavailable",
        message: "Please readmit observation with the current source.",
      }),
    );
    f.observation.setEligible(true);
    await vi.advanceTimersByTimeAsync(0);
    expect(f.transport.subscribe).toHaveBeenCalledTimes(2);
    expect(f.store.getState().envelope).toEqual(envelope(1));
    f.observation.setEligible(false);
    await vi.advanceTimersByTimeAsync(0);
  });

  it("observes consecutive General Run, Disconnect, Recover, and Stop transitions", async () => {
    const f = fixture();
    let current = envelope(0);
    f.transport.subscribe.mockImplementation(async () => ({
      identity: current.identity,
    }));
    f.transport.read.mockImplementation(async () => current);
    f.observation.setEligible(true);
    await vi.advanceTimersByTimeAsync(0);

    const transitions = [
      { worker: "run", attachment: null },
      { worker: "run", attachment: "first" },
      { worker: "run", attachment: null },
      { worker: "detached", attachment: null },
      { worker: "recover", attachment: null },
      { worker: "recover", attachment: "recovered" },
      { worker: "stopped", attachment: null },
      { worker: "run-again", attachment: "next" },
    ];
    for (const [index, { worker, attachment }] of transitions.entries()) {
      const previous = current.identity;
      current = envelope(0, {
        ...identity,
        worker_instance_id: worker,
        rio_attachment_id: attachment,
        connection_id: `connection-${index}`,
        subscription_id: `subscription-${index}`,
      });
      current.snapshot.service_ready = attachment !== null;
      current.snapshot.authorized = attachment !== null;
      f.hint({
        ...current.identity,
        subscription_id: previous.subscription_id,
      });
      await vi.advanceTimersByTimeAsync(0);
      expect(f.store.getState().unavailable).toBeNull();
      expect(f.store.getState().envelope).toEqual(current);
    }

    expect(f.transport.subscribe).toHaveBeenCalledTimes(transitions.length + 1);
    expect(f.transport.unsubscribe).toHaveBeenCalledTimes(transitions.length);
    f.observation.setEligible(false);
    await vi.advanceTimersByTimeAsync(0);
  });

  it("bounds source replacements that never yield a current snapshot", async () => {
    const f = fixture();
    f.transport.read.mockRejectedValue(
      normalizeCommandError({
        kind: "state",
        code: "client_unavailable",
        message: "Native state source was replaced",
      }),
    );
    f.observation.setEligible(true);
    await vi.advanceTimersByTimeAsync(0);
    expect(f.transport.subscribe).toHaveBeenCalledTimes(4);
    expect(f.transport.unsubscribe).toHaveBeenCalledTimes(4);
    expect(f.store.getState().unavailable).toBe(
      "Native state source keeps changing",
    );
    expect(f.observation.canRetry()).toBe(true);
    f.observation.setEligible(false);
    await vi.advanceTimersByTimeAsync(0);
  });

  it("waits for both cleanup operations and Connect before remount", async () => {
    const f = fixture();
    const native = deferred<void>();
    const webview = deferred<void>();
    f.transport.unsubscribe.mockReturnValueOnce(native.promise);
    f.remove.mockReturnValueOnce(webview.promise);
    f.observation.setEligible(true);
    await vi.advanceTimersByTimeAsync(0);
    f.observation.setEligible(false);
    f.observation.setEligible(true);
    const connectSettled = f.observation.beginConnect();
    expect(f.observation.beginConnect()).toBeNull();
    await vi.advanceTimersByTimeAsync(0);
    native.resolve();
    await vi.advanceTimersByTimeAsync(0);
    expect(f.transport.listen).toHaveBeenCalledTimes(1);
    webview.resolve();
    await vi.advanceTimersByTimeAsync(0);
    expect(f.transport.listen).toHaveBeenCalledTimes(1);
    connectSettled?.();
    await vi.advanceTimersByTimeAsync(0);
    expect(f.transport.listen).toHaveBeenCalledTimes(2);
    f.observation.setEligible(false);
    await vi.advanceTimersByTimeAsync(0);
  });

  it("surfaces subscription failure and retries without overlapping setup", async () => {
    const f = fixture();
    const admission = deferred<{ identity: NativeStateIdentity }>();
    f.transport.subscribe.mockReturnValueOnce(admission.promise);
    f.observation.setEligible(true);
    f.observation.retry();
    await vi.advanceTimersByTimeAsync(0);
    expect(f.transport.listen).toHaveBeenCalledTimes(1);
    admission.reject(new Error("subscription denied"));
    await vi.advanceTimersByTimeAsync(0);
    expect(f.store.getState().unavailable).toContain("subscription denied");
    expect(f.remove).toHaveBeenCalledTimes(1);
    f.observation.retry();
    await vi.advanceTimersByTimeAsync(0);
    expect(f.store.getState().envelope).toEqual(envelope(1));
    f.observation.setEligible(false);
    await vi.advanceTimersByTimeAsync(0);
  });

  it("keeps the start deadline when Retry arrives and cleans up late admission", async () => {
    const f = fixture();
    const admission = deferred<{ identity: NativeStateIdentity }>();
    f.transport.subscribe.mockReturnValueOnce(admission.promise);
    f.observation.setEligible(true);
    await vi.advanceTimersByTimeAsync(4_900);
    f.observation.retry();
    await vi.advanceTimersByTimeAsync(100);
    expect(f.store.getState().unavailable).toContain("timed out");
    expect(f.transport.subscribe).toHaveBeenCalledTimes(1);
    admission.resolve({ identity });
    await vi.advanceTimersByTimeAsync(0);
    expect(f.transport.read).not.toHaveBeenCalled();
    expect(f.transport.unsubscribe).toHaveBeenCalledWith("sub");
    expect(f.remove).toHaveBeenCalledTimes(1);
  });

  it("bounds continuous dirty reads and stops querying when idle", async () => {
    const f = fixture();
    f.observation.setEligible(true);
    await vi.advanceTimersByTimeAsync(500);
    expect(f.transport.read).toHaveBeenCalledTimes(1);
    f.transport.read.mockImplementation(async () => {
      f.hint();
      return envelope(2);
    });
    f.hint();
    await vi.advanceTimersByTimeAsync(1_250);
    expect(f.transport.read).toHaveBeenCalledTimes(4);
    expect(f.store.getState().unavailable).toContain("keeps changing");
    expect(f.transport.unsubscribe).toHaveBeenCalledTimes(1);
    expect(f.remove).toHaveBeenCalledTimes(1);
  });

  it.each([
    "native",
    "webview",
  ])("quarantines failed %s removal", async (kind) => {
    const f = fixture();
    const removal = kind === "native" ? f.transport.unsubscribe : f.remove;
    removal.mockRejectedValueOnce(new Error("failed removal"));
    f.observation.setEligible(true);
    await vi.advanceTimersByTimeAsync(0);
    f.observation.setEligible(false);
    f.observation.setEligible(true);
    await vi.advanceTimersByTimeAsync(0);
    f.observation.retry();
    expect(f.store.getState().unavailable).toContain("Restart Kiki");
    expect(f.transport.listen).toHaveBeenCalledTimes(1);
  });
});

it("parks only persisted pagehide and reloads once on persisted restore", () => {
  const target = new EventTarget();
  const reload = vi.fn();
  const lifecycle = createDocumentLifecycle(target, reload);
  target.dispatchEvent(
    new PageTransitionEvent("pagehide", { persisted: false }),
  );
  target.dispatchEvent(
    new PageTransitionEvent("pageshow", { persisted: true }),
  );
  expect(lifecycle.isParked()).toBe(false);
  expect(reload).not.toHaveBeenCalled();
  target.dispatchEvent(
    new PageTransitionEvent("pagehide", { persisted: true }),
  );
  expect(lifecycle.isParked()).toBe(true);
  target.dispatchEvent(
    new PageTransitionEvent("pageshow", { persisted: true }),
  );
  target.dispatchEvent(
    new PageTransitionEvent("pageshow", { persisted: true }),
  );
  expect(reload).toHaveBeenCalledOnce();
  expect(lifecycle.isParked()).toBe(true);
});

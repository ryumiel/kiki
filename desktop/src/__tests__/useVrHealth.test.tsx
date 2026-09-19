import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { vrHealthDiagnostics } from "../core/vrHealthDiagnostics";
import { useVrHealth } from "../hooks/useVrHealth";

const { getVrHealth } = vi.hoisted(() => ({ getVrHealth: vi.fn() }));

vi.mock("../core/vrApi", () => ({ getVrHealth }));

const fresh = {
  producer_available: true,
  producer_alive: true,
  snapshot_age_ms: 0,
  last_payload_age_ms: null,
  last_publication_age_ms: null,
  consumer_liveness_known: false,
  consumer_alive: false,
};

describe("useVrHealth", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    getVrHealth.mockReset();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("expires a hung poll without preserving a fresh worker observation", async () => {
    getVrHealth
      .mockResolvedValueOnce(fresh)
      .mockImplementation(() => new Promise(() => {}));
    const { result } = renderHook(() => useVrHealth());
    await act(async () => {
      await Promise.resolve();
    });
    expect(result.current.status).toEqual(fresh);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(5_000);
    });
    const localAge =
      result.current.nowMs -
      (result.current.observedAtMs ?? result.current.nowMs);
    expect(vrHealthDiagnostics(result.current.status, localAge)[0].state).toBe(
      "advisory",
    );
  });

  it("does not allow an older response to supersede a newer observation", async () => {
    let resolveOlder!: (value: typeof fresh) => void;
    const older = new Promise<typeof fresh>((resolve) => {
      resolveOlder = resolve;
    });
    getVrHealth
      .mockReturnValueOnce(older)
      .mockResolvedValueOnce({ ...fresh, snapshot_age_ms: 10 });
    const { result } = renderHook(() => useVrHealth());

    await act(async () => {
      await vi.advanceTimersByTimeAsync(2_000);
    });
    expect(result.current.status?.snapshot_age_ms).toBe(10);
    await act(async () => {
      resolveOlder({ ...fresh, snapshot_age_ms: 999 });
    });
    expect(result.current.status?.snapshot_age_ms).toBe(10);
  });

  it("recovers when a later response follows a slow earlier response", async () => {
    let resolveSlow!: (value: typeof fresh) => void;
    const slow = new Promise<typeof fresh>((resolve) => {
      resolveSlow = resolve;
    });
    getVrHealth
      .mockReturnValueOnce(slow)
      .mockRejectedValueOnce(new Error("timeout"));
    getVrHealth.mockResolvedValueOnce({ ...fresh, snapshot_age_ms: 25 });
    const { result } = renderHook(() => useVrHealth());

    await act(async () => {
      await vi.advanceTimersByTimeAsync(2_000);
    });
    expect(result.current.status).toBeNull();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2_000);
    });
    expect(result.current.status?.snapshot_age_ms).toBe(25);
    await act(async () => {
      resolveSlow({ ...fresh, snapshot_age_ms: 999 });
    });
    expect(result.current.status?.snapshot_age_ms).toBe(25);
  });

  it("clears failed polling evidence and stops polling after unmount", async () => {
    getVrHealth
      .mockResolvedValueOnce(fresh)
      .mockRejectedValueOnce(new Error("unavailable"));
    const { result, unmount } = renderHook(() => useVrHealth());
    await act(async () => {
      await Promise.resolve();
    });
    expect(result.current.status).toEqual(fresh);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2_000);
    });
    expect(result.current.status).toBeNull();
    unmount();
    const calls = getVrHealth.mock.calls.length;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(4_000);
    });
    expect(getVrHealth).toHaveBeenCalledTimes(calls);
  });
});

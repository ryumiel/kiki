import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAutoSave } from "../hooks/useAutoSave";
import { useToastStore } from "../stores/toastStore";

beforeEach(() => {
  useToastStore.setState({ toasts: [] });
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
});

describe("useAutoSave", () => {
  it("does NOT save when enabled: false", async () => {
    const saveFn = vi.fn().mockResolvedValue(undefined);
    renderHook(() => useAutoSave(saveFn, { value: 1 }, { enabled: false }));

    await act(async () => {
      vi.advanceTimersByTime(2000);
    });

    expect(saveFn).not.toHaveBeenCalled();
  });

  it("does NOT save immediately when enabled first becomes true (baseline gate)", async () => {
    const saveFn = vi.fn().mockResolvedValue(undefined);
    const { rerender } = renderHook(
      ({ enabled, data }: { enabled: boolean; data: { value: number } }) =>
        useAutoSave(saveFn, data, { enabled }),
      { initialProps: { enabled: false, data: { value: 1 } } },
    );

    // Enable without changing data
    rerender({ enabled: true, data: { value: 1 } });

    await act(async () => {
      vi.advanceTimersByTime(2000);
    });

    expect(saveFn).not.toHaveBeenCalled();
  });

  it("saves when enabled is true AND data changes", async () => {
    const saveFn = vi.fn().mockResolvedValue(undefined);
    const { rerender } = renderHook(
      ({ enabled, data }: { enabled: boolean; data: { value: number } }) =>
        useAutoSave(saveFn, data, { enabled, debounceMs: 500 }),
      { initialProps: { enabled: false, data: { value: 1 } } },
    );

    // Enable (sets baseline, does not save)
    rerender({ enabled: true, data: { value: 1 } });

    // Change data
    rerender({ enabled: true, data: { value: 2 } });

    await act(async () => {
      vi.advanceTimersByTime(600);
    });

    expect(saveFn).toHaveBeenCalledOnce();
  });

  it("debounces — two rapid changes trigger only one save", async () => {
    const saveFn = vi.fn().mockResolvedValue(undefined);
    const { rerender } = renderHook(
      ({ enabled, data }: { enabled: boolean; data: { value: number } }) =>
        useAutoSave(saveFn, data, { enabled, debounceMs: 500 }),
      { initialProps: { enabled: false, data: { value: 1 } } },
    );

    rerender({ enabled: true, data: { value: 1 } });
    rerender({ enabled: true, data: { value: 2 } });

    // Second change before debounce fires
    await act(async () => {
      vi.advanceTimersByTime(300);
    });

    rerender({ enabled: true, data: { value: 3 } });

    await act(async () => {
      vi.advanceTimersByTime(600);
    });

    expect(saveFn).toHaveBeenCalledOnce();
    expect(saveFn).toHaveBeenCalledWith({ value: 3 });
  });

  it("respects custom debounceMs of 1000ms", async () => {
    const saveFn = vi.fn().mockResolvedValue(undefined);
    const { rerender } = renderHook(
      ({ enabled, data }: { enabled: boolean; data: { value: number } }) =>
        useAutoSave(saveFn, data, { enabled, debounceMs: 1000 }),
      { initialProps: { enabled: false, data: { value: 1 } } },
    );

    rerender({ enabled: true, data: { value: 1 } });
    rerender({ enabled: true, data: { value: 2 } });

    // 500ms — should not have fired yet
    await act(async () => {
      vi.advanceTimersByTime(500);
    });
    expect(saveFn).not.toHaveBeenCalled();

    // Full 1000ms
    await act(async () => {
      vi.advanceTimersByTime(600);
    });
    expect(saveFn).toHaveBeenCalledOnce();
  });

  it("calls showToast success on successful save", async () => {
    const saveFn = vi.fn().mockResolvedValue(undefined);
    const { rerender } = renderHook(
      ({ enabled, data }: { enabled: boolean; data: { value: number } }) =>
        useAutoSave(saveFn, data, { enabled, debounceMs: 100 }),
      { initialProps: { enabled: false, data: { value: 1 } } },
    );

    rerender({ enabled: true, data: { value: 1 } });
    rerender({ enabled: true, data: { value: 2 } });

    await act(async () => {
      vi.advanceTimersByTime(200);
    });

    const toasts = useToastStore.getState().toasts;
    expect(
      toasts.some(
        (t) => t.severity === "success" && t.message === "Settings saved",
      ),
    ).toBe(true);
  });

  it("calls showToast error on failed save", async () => {
    const saveFn = vi.fn().mockRejectedValue(new Error("disk full"));
    const { rerender } = renderHook(
      ({ enabled, data }: { enabled: boolean; data: { value: number } }) =>
        useAutoSave(saveFn, data, { enabled, debounceMs: 100 }),
      { initialProps: { enabled: false, data: { value: 1 } } },
    );

    rerender({ enabled: true, data: { value: 1 } });
    rerender({ enabled: true, data: { value: 2 } });

    await act(async () => {
      vi.advanceTimersByTime(200);
    });

    const toasts = useToastStore.getState().toasts;
    expect(
      toasts.some(
        (t) => t.severity === "error" && t.message.includes("disk full"),
      ),
    ).toBe(true);
  });

  // Regression: issue #107 — prior to the fix, passing a fresh `saveFn`
  // reference every render (as components do when they inline the arrow
  // instead of memoizing) caused the debounce timer to be cancelled by the
  // useEffect cleanup without being rescheduled, silently dropping saves.
  // In Kiki this fires whenever `world-model-changed` events re-render App
  // during the 500ms debounce window. This test models the real scenario:
  // stable `data` reference (from React state) but fresh `saveFn` arrow
  // every render. See useAutoSave.ts ref-pattern comment.
  it("survives re-renders with a fresh saveFn reference mid-debounce (#107)", async () => {
    const innerSave = vi.fn().mockResolvedValue(undefined);
    // Stable data references, as React useState provides.
    const baselineData = { value: 1 };
    const changedData = { value: 2 };
    const { rerender } = renderHook(
      ({ data }: { data: { value: number } }) =>
        // Fresh inline arrow every render — mirrors VrOverlaySettings /
        // AudioPttTab call sites.
        useAutoSave((d: { value: number }) => innerSave(d), data, {
          enabled: true,
          debounceMs: 500,
        }),
      { initialProps: { data: baselineData } },
    );

    // User changes the setting: data reference changes, debounce scheduled.
    rerender({ data: changedData });

    // Parent re-renders (simulating world-store updates) WITHOUT changing
    // `data`. Before the fix these re-renders cycled the effect via the
    // unstable `saveFn` dep, clearing the timer without rescheduling.
    await act(async () => {
      vi.advanceTimersByTime(200);
    });
    rerender({ data: changedData });
    rerender({ data: changedData });
    rerender({ data: changedData });

    await act(async () => {
      vi.advanceTimersByTime(400);
    });

    expect(innerSave).toHaveBeenCalledOnce();
    expect(innerSave).toHaveBeenCalledWith(changedData);
  });

  it("returns saving: true during save, false after", async () => {
    let resolveSave!: () => void;
    const saveFn = vi.fn().mockImplementation(
      () =>
        new Promise<void>((resolve) => {
          resolveSave = resolve;
        }),
    );

    const { rerender, result } = renderHook(
      ({ enabled, data }: { enabled: boolean; data: { value: number } }) =>
        useAutoSave(saveFn, data, { enabled, debounceMs: 100 }),
      { initialProps: { enabled: false, data: { value: 1 } } },
    );

    rerender({ enabled: true, data: { value: 1 } });
    rerender({ enabled: true, data: { value: 2 } });

    // Trigger debounce
    await act(async () => {
      vi.advanceTimersByTime(200);
    });

    expect(result.current.saving).toBe(true);

    // Resolve the save
    await act(async () => {
      resolveSave();
    });

    expect(result.current.saving).toBe(false);
  });
});

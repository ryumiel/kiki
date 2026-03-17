import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { showToast, useToastStore } from "../stores/toastStore";

beforeEach(() => {
  useToastStore.setState({ toasts: [] });
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
});

describe("toastStore — addToast", () => {
  it("addToast creates an entry", () => {
    useToastStore.getState().addToast({ severity: "info", message: "Hello" });
    const { toasts } = useToastStore.getState();
    expect(toasts).toHaveLength(1);
    expect(toasts[0].message).toBe("Hello");
    expect(toasts[0].severity).toBe("info");
    expect(toasts[0].id).toMatch(/^toast-/);
  });

  it("removeToast removes the entry", () => {
    useToastStore.getState().addToast({ severity: "success", message: "Done" });
    const { toasts } = useToastStore.getState();
    const id = toasts[0].id;
    useToastStore.getState().removeToast(id);
    expect(useToastStore.getState().toasts).toHaveLength(0);
  });

  it("max 5 toasts enforced — 6th evicts oldest non-persistent", () => {
    for (let i = 0; i < 6; i++) {
      useToastStore
        .getState()
        .addToast({ severity: "info", message: `msg-${i}` });
    }
    const { toasts } = useToastStore.getState();
    expect(toasts).toHaveLength(5);
    // msg-0 should be evicted (oldest non-persistent)
    expect(toasts.find((t) => t.message === "msg-0")).toBeUndefined();
    expect(toasts[toasts.length - 1].message).toBe("msg-5");
  });
});

describe("toastStore — eviction policy", () => {
  it("eviction skips persistent toasts", () => {
    // Add 5 toasts where the first is persistent
    useToastStore.getState().addToast({
      severity: "warning",
      message: "persistent",
      persistent: true,
    });
    for (let i = 1; i < 5; i++) {
      useToastStore
        .getState()
        .addToast({ severity: "info", message: `msg-${i}` });
    }
    expect(useToastStore.getState().toasts).toHaveLength(5);

    // 6th toast should evict msg-1 (oldest non-persistent), not the persistent one
    useToastStore.getState().addToast({ severity: "info", message: "new" });
    const { toasts } = useToastStore.getState();
    expect(toasts).toHaveLength(5);
    expect(toasts.find((t) => t.message === "persistent")).toBeDefined();
    expect(toasts.find((t) => t.message === "msg-1")).toBeUndefined();
    expect(toasts.find((t) => t.message === "new")).toBeDefined();
  });

  it("when all 5 are persistent, 6th is dropped (not shown)", () => {
    for (let i = 0; i < 5; i++) {
      useToastStore
        .getState()
        .addToast({ severity: "warning", message: `p-${i}`, persistent: true });
    }
    useToastStore.getState().addToast({ severity: "info", message: "dropped" });
    const { toasts } = useToastStore.getState();
    expect(toasts).toHaveLength(5);
    expect(toasts.find((t) => t.message === "dropped")).toBeUndefined();
  });
});

describe("toastStore — default durations", () => {
  it("info defaults to 3000ms", () => {
    useToastStore.getState().addToast({ severity: "info", message: "x" });
    expect(useToastStore.getState().toasts[0].duration).toBe(3000);
  });

  it("success defaults to 3000ms", () => {
    useToastStore.getState().addToast({ severity: "success", message: "x" });
    expect(useToastStore.getState().toasts[0].duration).toBe(3000);
  });

  it("warning defaults to 5000ms", () => {
    useToastStore.getState().addToast({ severity: "warning", message: "x" });
    expect(useToastStore.getState().toasts[0].duration).toBe(5000);
  });

  it("error defaults to 8000ms", () => {
    useToastStore.getState().addToast({ severity: "error", message: "x" });
    expect(useToastStore.getState().toasts[0].duration).toBe(8000);
  });

  it("custom duration overrides default", () => {
    useToastStore
      .getState()
      .addToast({ severity: "info", message: "x", duration: 1500 });
    expect(useToastStore.getState().toasts[0].duration).toBe(1500);
  });
});

describe("showToast convenience export", () => {
  it("calls addToast via getState", () => {
    showToast("error", "Something failed");
    const { toasts } = useToastStore.getState();
    expect(toasts).toHaveLength(1);
    expect(toasts[0].severity).toBe("error");
    expect(toasts[0].message).toBe("Something failed");
  });

  it("passes optional persistent flag", () => {
    showToast("warning", "Persistent", { persistent: true });
    expect(useToastStore.getState().toasts[0].persistent).toBe(true);
  });
});

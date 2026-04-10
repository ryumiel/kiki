import { afterEach, describe, expect, it, vi } from "vitest";
import { addJitter } from "./jitter";

describe("addJitter", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("returns delay * 0.5 at minimum (rng = 0)", () => {
    vi.spyOn(Math, "random").mockReturnValue(0);
    expect(addJitter(3000)).toBe(1500);
  });

  it("returns delay unchanged at midpoint (rng = 0.5)", () => {
    vi.spyOn(Math, "random").mockReturnValue(0.5);
    expect(addJitter(3000)).toBe(3000);
  });

  it("approaches delay * 1.5 at maximum (rng -> 1)", () => {
    vi.spyOn(Math, "random").mockReturnValue(0.999);
    expect(addJitter(3000)).toBe(4497);
  });

  it("reaches delay * 1.5 exactly when rng rounds to upper bound", () => {
    vi.spyOn(Math, "random").mockReturnValue(0.9999);
    expect(addJitter(3000)).toBe(4500);
  });

  it("returns 0 when delay is 0", () => {
    expect(addJitter(0)).toBe(0);
  });

  it("returns delay unchanged when factor is 0", () => {
    expect(addJitter(3000, 0)).toBe(3000);
  });

  it("never returns a negative value", () => {
    vi.spyOn(Math, "random").mockReturnValue(0);
    // factor=1.5 means jitter range is +-150%, minimum would be delay * -0.5
    // but Math.max(0, ...) clamps it
    expect(addJitter(100, 1.5)).toBe(0);
  });

  it("produces values in [0.5*delay, 1.5*delay] with default factor", () => {
    for (let i = 0; i < 100; i++) {
      const result = addJitter(3000);
      expect(result).toBeGreaterThanOrEqual(1500);
      expect(result).toBeLessThanOrEqual(4500);
    }
  });
});

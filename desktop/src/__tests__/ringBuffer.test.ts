// @vitest-environment node

import { describe, expect, it } from "vitest";
import { pushToRing } from "../lib/ringBuffer";

describe("pushToRing", () => {
  it("appends to an empty array", () => {
    const result = pushToRing<number>([], 1, 3);
    expect(result).toEqual([1]);
  });

  it("appends when under capacity", () => {
    const result = pushToRing([1, 2], 3, 5);
    expect(result).toEqual([1, 2, 3]);
  });

  it("wraps correctly when at max capacity — oldest item dropped", () => {
    const result = pushToRing([1, 2, 3], 4, 3);
    expect(result).toEqual([2, 3, 4]);
  });

  it("items are in insertion order after multiple wraps", () => {
    let buf: number[] = [];
    for (let i = 1; i <= 5; i++) {
      buf = pushToRing(buf, i, 3);
    }
    // After pushing 1..5 with maxSize=3: last three pushed are 3,4,5
    expect(buf).toEqual([3, 4, 5]);
  });

  it("returns a new array reference (zustand immutability)", () => {
    const original = [1, 2];
    const result = pushToRing(original, 3, 5);
    expect(result).not.toBe(original);
  });

  it("returns a new array reference even when at capacity", () => {
    const original = [1, 2, 3];
    const result = pushToRing(original, 4, 3);
    expect(result).not.toBe(original);
  });

  it("handles maxSize of 1", () => {
    const result = pushToRing([99], 42, 1);
    expect(result).toEqual([42]);
  });

  it("handles maxSize of 0 — returns empty array", () => {
    const result = pushToRing([1, 2], 3, 0);
    expect(result).toEqual([]);
  });

  it("does not mutate the original array", () => {
    const original = [1, 2, 3];
    pushToRing(original, 4, 3);
    expect(original).toEqual([1, 2, 3]);
  });
});

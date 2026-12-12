import { expect, it } from "vitest";
import { PlayoutClock } from "./characterReceiver";

it("anchors after warm-up and advances only with new audio observations", () => {
  const clock = new PlayoutClock();
  expect(clock.observe(42, undefined, 48000)).toBe(0);
  expect(clock.observe(43, 1, 48000)).toBe(0);
  expect(clock.observe(43.25, 2, 48000)).toBe(6000);
  expect(clock.observe(43.5, 2, 48000)).toBe(6000);
  expect(clock.observe(43.6, undefined, 48000)).toBe(6000);
  expect(clock.observe(43.125, 3, 48000)).toBe(6000);
  expect(clock.observe(44, 4, 2400 + 6000)).toBe(8400);
  expect(new PlayoutClock().observe(44, 5, 48000)).toBe(0);
});

it("completes a drained short response without trailing audio packets", () => {
  const c = new PlayoutClock();
  expect(c.observe(2, 10, 0)).toBe(0);
  expect(c.observe(2.025, 10, 480, true)).toBe(480);
  const cold = new PlayoutClock();
  expect(cold.observe(0, 1, 480, true)).toBe(0);
  expect(cold.observe(0.025, 1, 480, true)).toBe(480);
});
it("bridges only a bounded drain tail with a moving media clock", () => {
  const c = new PlayoutClock();
  c.observe(0, 1, 24000);
  expect(c.observe(0.96, 2, 24000)).toBe(23040);
  expect(c.observe(0.96, 2, 24000, true)).toBe(23040);
  expect(c.observe(1, 2, 24000)).toBe(23040);
  expect(c.observe(1, 2, 24000, true)).toBe(24000);
  const stalled = new PlayoutClock();
  stalled.observe(0, 1, 24000);
  expect(stalled.observe(1, 1, 24000, true)).toBe(0);
});

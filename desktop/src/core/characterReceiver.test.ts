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

import { expect, it } from "vitest";
import {
  PlayoutClock,
  PressGate,
  QuietBoundary,
  SpeechOnset,
} from "./characterReceiver";

it("does not count advancing idle RTP when playing and drain overtake speech", () => {
  const onset = new SpeechOnset();
  const clock = new PlayoutClock();
  let time = 0;
  const poll = (energy: number, active = true) => {
    time += 0.05;
    const audible = onset.observe(
      { time, source: 1, rtp: time * 48000, energy, duration: time },
      active,
    );
    return clock.observe(time, time, audible ? 480 : 0, true);
  };
  expect(poll(4, false)).toBe(0);
  for (let i = 0; i < 10; i++) expect(poll(4)).toBe(0);
  expect(poll(4.1)).toBe(480);
  expect(
    onset.observe(
      { source: 1, time, rtp: 72000, energy: 4.1, duration: time },
      false,
    ),
  ).toBe(false);
});

it("requires continuous quiet playout after cancellation across RTP wrap", () => {
  const gate = new QuietBoundary();
  let rtp = 0xffffefff,
    time = 0,
    energy = 0;
  const sample = (noise = 0, source = 1, advance = true) => {
    time += 0.05;
    energy += noise;
    if (advance) rtp = (rtp + 2400) >>> 0;
    return gate.observe({ source, rtp, time, energy, duration: time });
  };
  expect(sample()).toBe(false);
  for (const reset of [
    () => sample(0.001),
    () => sample(0, 2),
    () => sample(0, 1, false),
  ]) {
    for (let i = 0; i < 3; i++) expect(sample()).toBe(false);
    expect(reset()).toBe(false);
  }
  for (let i = 0; i < 3; i++) expect(sample()).toBe(false);
  expect(sample()).toBe(true);
});

it("holds mute through rapid PTT release until a fresh live poll", () => {
  const press = new PressGate();
  const video = document.createElement("video");
  const pending = press.beginPoll();
  press.change(true, video);
  const during = press.beginPoll();
  press.change(false, video);
  press.confirm(video, pending);
  press.confirm(video, during);
  expect(video.muted).toBe(true);
  press.confirm(video, press.beginPoll());
  expect(video.muted).toBe(false);
});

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
it.each([
  0.045, 0.085,
])("allows IPC latency of a %s second poll around drain", (interval) => {
  for (const delayed of [true, false]) {
    const c = new PlayoutClock();
    c.observe(1, 5, 0);
    if (delayed) expect(c.observe(1 + interval, 5, 480)).toBe(0);
    expect(c.observe(1 + interval * (delayed ? 2 : 1), 5, 480, true)).toBe(480);
  }
  const stale = new PlayoutClock();
  stale.observe(1, 5, 0);
  expect(stale.observe(2, 5, 480, true)).toBe(0);
});
it.each([
  960, 961, 1440, 2040, 2041, 6000, 6001,
])("bounds a %i sample response by observed media time", (count) => {
  for (const playing of [false, true]) {
    const c = new PlayoutClock();
    c.observe(2, 10, playing ? count : 0);
    expect(c.observe(2.085, 10, count, true)).toBe(count <= 2040 ? count : 0);
    expect(c.observe(2.25, 10, count, true)).toBe(count <= 6000 ? count : 0);
  }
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

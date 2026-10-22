import { afterEach, expect, it, vi } from "vitest";
import { PcmPacer } from "./pcm-pacer";

afterEach(() => vi.useRealTimers());

it("uses cumulative sample deadlines despite per-send work and partial packets", async () => {
  vi.useFakeTimers();
  let now = 0;
  const pacer = new PcmPacer(24_000, () => now);
  const signal = new AbortController().signal;
  const sent: number[] = [];
  for (const size of [480, 480, 240, 480]) {
    const wait = pacer.wait(size, signal, () => true);
    await vi.advanceTimersByTimeAsync(0);
    while (vi.getTimerCount()) {
      now += 1;
      await vi.advanceTimersByTimeAsync(1);
    }
    expect(await wait).toBe(true);
    sent.push(now);
    now += 2; // Callback/send overhead must not accumulate into packet cadence.
  }
  expect(sent).toEqual([0, 20, 40, 50]);
});

it("bounds catch-up after a stalled producer and resumes sample cadence", async () => {
  vi.useFakeTimers();
  let now = 0;
  const pacer = new PcmPacer(24_000, () => now);
  const signal = new AbortController().signal;
  expect(await pacer.wait(480, signal, () => true)).toBe(true);
  now = 1000;
  for (let i = 0; i < 3; i++)
    expect(await pacer.wait(480, signal, () => true)).toBe(true);
  let resolved = false;
  const next = pacer
    .wait(480, signal, () => true)
    .then((ok) => {
      resolved = true;
      return ok;
    });
  await vi.advanceTimersByTimeAsync(0);
  expect(resolved).toBe(false);
  now += 20;
  await vi.advanceTimersByTimeAsync(20);
  expect(await next).toBe(true);
});

it("wakes cancelled waits and rejects a retired turn after a timer", async () => {
  vi.useFakeTimers();
  let now = 0;
  const pacer = new PcmPacer(24_000, () => now);
  const controller = new AbortController();
  await pacer.wait(480, controller.signal, () => true);
  const pending = pacer.wait(480, controller.signal, () => true);
  controller.abort();
  expect(await pending).toBe(false);
  expect(vi.getTimerCount()).toBe(0);

  const second = new PcmPacer(24_000, () => now);
  const signal = new AbortController().signal;
  let active = true;
  await second.wait(480, signal, () => active);
  const retired = second.wait(480, signal, () => active);
  active = false;
  now = 20;
  await vi.advanceTimersByTimeAsync(20);
  expect(await retired).toBe(false);
});

it("bounds catch-up when the event loop stalls inside an outstanding timer", async () => {
  vi.useFakeTimers();
  let now = 0;
  const pacer = new PcmPacer(24_000, () => now);
  const signal = new AbortController().signal;
  await pacer.wait(480, signal, () => true);
  const delayed = pacer.wait(480, signal, () => true);
  now = 1000;
  await vi.advanceTimersByTimeAsync(20);
  expect(await delayed).toBe(true);
  await pacer.wait(480, signal, () => true);
  await pacer.wait(480, signal, () => true);
  let resolved = false;
  const next = pacer
    .wait(480, signal, () => true)
    .then(() => {
      resolved = true;
    });
  await vi.advanceTimersByTimeAsync(0);
  expect(resolved).toBe(false);
  now += 20;
  await vi.advanceTimersByTimeAsync(20);
  await next;
});

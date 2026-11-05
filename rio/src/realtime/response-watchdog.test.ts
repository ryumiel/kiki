import { afterEach, expect, it, vi } from "vitest";
import { ResponseWatchdog } from "./response-watchdog";

const trackers: ResponseWatchdog[] = [];
afterEach(() => {
  for (const tracker of trackers.splice(0)) tracker.finish("test_cleanup");
  vi.useRealTimers();
});
function fixture() {
  vi.useFakeTimers();
  const report = vi.fn();
  const expire = vi.fn();
  const tracker = new ResponseWatchdog(report, expire, () => Date.now());
  trackers.push(tracker);
  tracker.start(7);
  tracker.bind("r1");
  return { tracker, report, expire };
}
it("preserves progressing audio past 30s then expires on inactivity", () => {
  const { tracker, report, expire } = fixture();
  for (let i = 0; i < 4; ++i) {
    vi.advanceTimersByTime(20_000);
    tracker.progress("r1", 960);
  }
  expect(expire).not.toHaveBeenCalled();
  vi.advanceTimersByTime(30_000);
  expect(expire).toHaveBeenCalledTimes(1);
  expect(report).toHaveBeenLastCalledWith(
    expect.objectContaining({
      reason: "inactivity_timeout",
      audioBytes: 3840,
      audioChunks: 4,
      audioDurationMs: 80,
      maxAudioGapMs: 20_000,
      lastAudioAgeMs: 30_000,
    }),
  );
});
it("bounds time before first progress", () => {
  const { report, expire } = fixture();
  vi.advanceTimersByTime(30_000);
  expect(expire).toHaveBeenCalledTimes(1);
  expect(report).toHaveBeenLastCalledWith(
    expect.objectContaining({
      reason: "first_progress_timeout",
      audioBytes: 0,
    }),
  );
});
it("bounds indefinite trickling independently of progress", () => {
  const { tracker, report, expire } = fixture();
  for (let i = 0; i < 14; ++i) {
    vi.advanceTimersByTime(20_000);
    tracker.progress("r1", 960);
  }
  vi.advanceTimersByTime(20_000);
  expect(expire).toHaveBeenCalledTimes(1);
  expect(report).toHaveBeenLastCalledWith(
    expect.objectContaining({ reason: "lifetime_timeout" }),
  );
});
it("does not renew cancellation on repeated interrupts or late progress", () => {
  const { tracker, report, expire } = fixture();
  tracker.cancel();
  vi.advanceTimersByTime(20_000);
  tracker.cancel();
  tracker.progress("r1", 960);
  vi.advanceTimersByTime(10_000);
  expect(expire).toHaveBeenCalledTimes(1);
  expect(report).toHaveBeenLastCalledWith(
    expect.objectContaining({
      reason: "cancellation_timeout",
      audioBytes: 0,
      ignoredEvents: 1,
    }),
  );
});
it("rejects mismatching and missing response identities for progress", () => {
  const { tracker, expire } = fixture();
  vi.advanceTimersByTime(20_000);
  expect(tracker.bind("other")).toBe(false);
  tracker.progress("other", 960);
  tracker.progress(undefined, 960);
  vi.advanceTimersByTime(10_000);
  expect(expire).toHaveBeenCalledTimes(1);
});
it("does not reset deadlines on duplicate creation", () => {
  const { tracker, expire } = fixture();
  vi.advanceTimersByTime(20_000);
  expect(tracker.bind("r1")).toBe(true);
  vi.advanceTimersByTime(10_000);
  expect(expire).toHaveBeenCalledTimes(1);
});
it("retires old timers and summarizes each successor exactly once", () => {
  const { tracker, report, expire } = fixture();
  vi.advanceTimersByTime(20_000);
  tracker.finish("response_done");
  tracker.finish("reset");
  tracker.start(7);
  tracker.bind("r2");
  vi.advanceTimersByTime(10_000);
  expect(expire).not.toHaveBeenCalled();
  tracker.progress("r1", 960);
  tracker.progress("r2", 960);
  tracker.finish("response_done");
  vi.advanceTimersByTime(400_000);
  expect(expire).not.toHaveBeenCalled();
  const terminal = report.mock.calls
    .map(([record]) => record)
    .filter((record) => record.reason !== "progress");
  expect(terminal).toHaveLength(2);
  expect(terminal.map((record) => record.requestSequence)).toEqual([1, 2]);
});
it("keeps audio ages distinct from transcript progress and reports abnormal resets", () => {
  const { tracker, report } = fixture();
  tracker.progress("r1", 960);
  vi.advanceTimersByTime(20_000);
  tracker.progress("r1");
  tracker.finish("reset");
  expect(report).toHaveBeenLastCalledWith(
    expect.objectContaining({
      reason: "reset",
      lastAudioAgeMs: 20_000,
      lastProgressAgeMs: 0,
      audioChunks: 1,
    }),
  );
});

it("never retains a malformed response identity in metadata", () => {
  const { tracker, report } = fixture();
  tracker.finish("reset");
  tracker.start(8);
  for (const id of [{ payload: "never log this" }, 42, "", "x".repeat(257)])
    expect(tracker.bind(id as unknown as string)).toBe(false);
  tracker.finish("reset");
  expect(report).toHaveBeenLastCalledWith(
    expect.objectContaining({ responseId: null }),
  );
  expect(JSON.stringify(report.mock.calls)).not.toContain("never log this");
});

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { type PcmDeliverySink, PcmOutput, pcmPrebufferMs } from "./pcm-output";

const diagnostics = vi.hoisted(() => vi.fn());
vi.mock("../logging", () => ({ createLogger: () => ({ info: diagnostics }) }));

it("keeps remainders and terminals scoped to their requests", () => {
  const events: unknown[] = [];
  const sink: PcmDeliverySink = {
    begin: (token) => {
      events.push(["begin", token]);
      return true;
    },
    data: (token, bytes) => events.push(["data", token, bytes.length]),
    final: (token) => events.push(["final", token]),
    abort: (token, reason) => events.push(["abort", token, reason]),
  };
  const output = new PcmOutput(sink);
  output.request("1");
  output.append("1", Buffer.alloc(1000));
  output.finish("1");
  output.generationDone("1", "completed");
  output.request("2");
  output.request("1");
  output.append("1", Buffer.alloc(960));
  output.finish("1");
  output.append("2", Buffer.alloc(20));
  output.generationDone("2", "completed");
  output.request("3");
  output.generationDone("2", "interrupted");
  output.generationDone("3", "completed");
  expect(events).toEqual([
    ["begin", "1"],
    ["data", "1", 960],
    ["data", "1", 40],
    ["final", "1"],
    ["begin", "2"],
    ["abort", "2", "incomplete"],
    ["begin", "3"],
    ["final", "3"],
  ]);
});

it("never remaps a request that was not admitted", () => {
  const events: string[] = [];
  const output = new PcmOutput({
    begin: () => false,
    data: () => events.push("data"),
    final: () => events.push("final"),
    abort: () => events.push("abort"),
  });
  output.request("1");
  output.append("1", Buffer.alloc(960));
  output.finish("1");
  output.generationDone("1", "completed");
  expect(events).toEqual([]);
});

describe("bounded initial prebuffering", () => {
  beforeEach(() => {
    diagnostics.mockClear();
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
  });
  afterEach(() => {
    vi.clearAllTimers();
    vi.restoreAllMocks();
    vi.useRealTimers();
  });

  function fixture(ms: number, admitted = true) {
    const frames: Array<{ token: string; at: number; bytes: Buffer }> = [];
    const terminals: Array<[string, string]> = [];
    const output = new PcmOutput(
      {
        begin: () => admitted,
        data: (token, bytes) =>
          frames.push({
            token,
            at: performance.now(),
            bytes: Buffer.from(bytes),
          }),
        final: (token) => terminals.push([token, "final"]),
        abort: (token, reason) => terminals.push([token, reason]),
      },
      ms,
    );
    return { output, frames, terminals };
  }

  it("validates the environment duration and permits a zero baseline", () => {
    expect(pcmPrebufferMs(undefined)).toBe(500);
    expect(pcmPrebufferMs("0")).toBe(0);
    expect(pcmPrebufferMs("2000")).toBe(2000);
    for (const invalid of [
      "",
      " ",
      "-1",
      "1.5",
      "NaN",
      "Infinity",
      "2001",
      "1e3",
      "500ms",
    ])
      expect(() => pcmPrebufferMs(invalid)).toThrow(RangeError);
    for (const invalid of [-1, 2001, Number.NaN, Number.POSITIVE_INFINITY, 0.5])
      expect(() => fixture(invalid)).toThrow(RangeError);
  });

  it("releases at the audio threshold and preserves bytes in order", () => {
    const { output, frames } = fixture(500);
    const first = Buffer.alloc(9600, 1);
    const second = Buffer.alloc(24000, 2);
    output.request("1");
    output.append("1", first);
    expect(frames).toHaveLength(0);
    vi.advanceTimersByTime(200);
    output.append("1", second);
    expect(Buffer.concat(frames.map((f) => f.bytes))).toEqual(
      Buffer.concat([first, second]),
    );
    expect(frames[0].at).toBe(200);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("bounds waiting from first PCM, including sub-frame PCM", () => {
    const { output, frames } = fixture(500);
    output.request("1");
    vi.advanceTimersByTime(1000);
    expect(vi.getTimerCount()).toBe(0);
    output.append("1", Buffer.alloc(8));
    vi.advanceTimersByTime(499);
    expect(frames).toHaveLength(0);
    vi.advanceTimersByTime(1);
    expect(frames.map((f) => [f.at, f.bytes.length])).toEqual([[1500, 8]]);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("releases a short trustworthy final promptly and finalizes zero PCM", () => {
    const { output, frames, terminals } = fixture(500);
    output.request("1");
    output.append("1", Buffer.alloc(1000));
    vi.advanceTimersByTime(100);
    output.finish("1");
    output.generationDone("1", "completed");
    expect(frames.map((f) => [f.at, f.bytes.length])).toEqual([
      [100, 960],
      [100, 40],
    ]);
    output.request("2");
    output.generationDone("2", "completed");
    expect(terminals).toEqual([
      ["1", "final"],
      ["2", "final"],
    ]);
    expect(vi.getTimerCount()).toBe(0);
  });

  it.each([
    "interrupted",
    "incomplete",
    "completed",
  ] as const)("discards held PCM on %s without trustworthy final", (outcome) => {
    const { output, frames, terminals } = fixture(500);
    output.request("1");
    output.append("1", Buffer.alloc(9600));
    output.generationDone("1", outcome);
    vi.advanceTimersByTime(1000);
    expect(frames).toHaveLength(0);
    expect(terminals).toEqual([
      ["1", outcome === "interrupted" ? "interrupted" : "incomplete"],
    ]);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("keeps a queued old timer, old final and duplicate request away from its successor", () => {
    const timers = vi.spyOn(globalThis, "setTimeout");
    const { output, frames, terminals } = fixture(500);
    output.request("1");
    output.append("1", Buffer.alloc(9600, 1));
    const oldTimer = timers.mock.calls[0][0] as () => void;
    output.request("2");
    output.append("2", Buffer.alloc(9600, 2));
    output.request("1");
    oldTimer();
    output.finish("1");
    output.generationDone("1", "completed");
    expect(frames).toHaveLength(0);
    output.finish("2");
    expect(frames.every((f) => f.token === "2")).toBe(true);
    expect(Buffer.concat(frames.map((f) => f.bytes))).toEqual(
      Buffer.alloc(9600, 2),
    );
    expect(terminals).toEqual([
      ["1", "incomplete"],
      ["2", "final"],
    ]);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("does not buffer or schedule requests that were not admitted", () => {
    const { output, frames, terminals } = fixture(2000, false);
    output.request("1");
    output.append("1", Buffer.alloc(48000));
    output.finish("1");
    output.generationDone("1", "completed");
    expect(vi.getTimerCount()).toBe(0);
    expect(frames).toHaveLength(0);
    expect(terminals).toHaveLength(0);
  });

  it("does not rebuffer after playback starts, even after an input gap", () => {
    const { output, frames } = fixture(100);
    output.request("1");
    output.append("1", Buffer.alloc(4800));
    expect(frames).toHaveLength(5);
    vi.advanceTimersByTime(1000);
    output.append("1", Buffer.alloc(960));
    expect(frames.at(-1)?.at).toBe(1000);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("compares identical bursty PCM against a modeled playback reservoir", () => {
    function run(ms: number) {
      const start = performance.now();
      const f = fixture(ms);
      f.output.request("1");
      f.output.append("1", Buffer.alloc(9600, 1)); // 200 ms of audio.
      vi.advanceTimersByTime(400);
      f.output.append("1", Buffer.alloc(38400, 2)); // 800 ms arrives after a 200 ms deficit.
      f.output.finish("1");
      f.output.generationDone("1", "completed");
      let end: number | null = null;
      let starvationMs = 0;
      for (const frame of f.frames) {
        if (end !== null) starvationMs += Math.max(0, frame.at - end);
        end = Math.max(frame.at, end ?? frame.at) + frame.bytes.length / 48;
      }
      return { ...f, first: f.frames[0].at - start, starvationMs };
    }
    const disabled = run(0);
    const enabled = run(500);
    expect(disabled.first).toBe(0);
    expect(disabled.starvationMs).toBe(200);
    expect(enabled.first).toBe(400);
    expect(enabled.starvationMs).toBe(0);
    expect(Buffer.concat(disabled.frames.map((f) => f.bytes))).toEqual(
      Buffer.concat(enabled.frames.map((f) => f.bytes)),
    );
  });

  it("reports startup holding separately from submission and input gaps", () => {
    const { output } = fixture(500);
    output.request("1");
    output.append("1", Buffer.alloc(4800));
    vi.advanceTimersByTime(400);
    output.append("1", Buffer.alloc(4800));
    output.finish("1");
    output.generationDone("1", "completed");
    expect(diagnostics).toHaveBeenLastCalledWith(
      expect.objectContaining({
        token: "1",
        phase: "completed",
        prebufferMs: 500,
        firstPcmMs: 0,
        firstSubmissionMs: 400,
        heldMs: 400,
        bufferedAudioMs: 200,
        maxInputGapMs: 400,
        sourceSamples: 4800,
        submittedSamples: 4800,
        releaseReason: "audio_final",
      }),
      "PCM startup diagnostics",
    );
    const record = diagnostics.mock.calls.at(-1)?.[0];
    expect(Object.values(record).some(Buffer.isBuffer)).toBe(false);
  });

  it("treats all-zero PCM as playable audio, not missing audio", () => {
    const { output, frames } = fixture(20);
    output.request("1");
    output.append("1", Buffer.alloc(960));
    expect(frames).toHaveLength(1);
    expect(frames[0].bytes).toEqual(Buffer.alloc(960));
  });
});

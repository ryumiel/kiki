import { beforeEach, describe, expect, it, vi } from "vitest";
import type { AudioStatusSnapshot } from "../contracts/AudioStatusSnapshot";
import { observeAudioStatus } from "../core/audioStatusObservation";

const mocks = vi.hoisted(() => ({ listen: vi.fn(), invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: mocks.listen }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
const deferred = <T>() => {
  let resolve!: (value: T) => void;
  let reject!: (reason: Error) => void;
  const promise = new Promise<T>((yes, no) => {
    resolve = yes;
    reject = no;
  });
  return { promise, resolve, reject };
};
const value = (sequence: number): AudioStatusSnapshot => ({
  sequence,
  status: "current",
  observed_at_ms: 1000,
  session: "not_requested",
  input_routes: [],
  output_routes: ["Speaker"],
  output_volume: 0.5,
  category: "AVAudioSessionCategorySoloAmbient",
  mode: "AVAudioSessionModeDefault",
  engine: "uninitialized",
  engine_running: null,
  input_voice_processing: null,
  output_voice_processing: null,
  input_muted: null,
  agc_enabled: null,
});
const settle = async () => {
  for (let i = 0; i < 5; i++) await Promise.resolve();
};
beforeEach(() => {
  mocks.listen.mockReset();
  mocks.invoke.mockReset();
});

describe("passive audio observation", () => {
  it("registers before reading, and an older initial reply cannot replace an event", async () => {
    const registration = deferred<() => void>();
    const initial = deferred<AudioStatusSnapshot>();
    mocks.listen.mockReturnValue(registration.promise);
    mocks.invoke.mockReturnValue(initial.promise);
    const receive = vi.fn();
    const stop = observeAudioStatus(receive, vi.fn());
    expect(mocks.listen).toHaveBeenCalledOnce();
    expect(mocks.invoke).not.toHaveBeenCalled();
    registration.resolve(vi.fn());
    await settle();
    expect(mocks.invoke).toHaveBeenCalledWith("get_audio_status", undefined);
    mocks.listen.mock.calls[0][1]({ payload: value(2) });
    initial.resolve(value(1));
    await settle();
    expect(receive.mock.calls.map(([v]) => v.sequence)).toEqual([2]);
    stop();
  });
  it("cleans delayed registration and rejects replies/events after disposal", async () => {
    const registration = deferred<() => void>();
    const unlisten = vi.fn();
    mocks.listen.mockReturnValue(registration.promise);
    const receive = vi.fn();
    const stop = observeAudioStatus(receive, vi.fn());
    stop();
    registration.resolve(unlisten);
    await settle();
    expect(unlisten).toHaveBeenCalledOnce();
    expect(mocks.invoke).not.toHaveBeenCalled();
    mocks.listen.mock.calls[0][1]({ payload: value(1) });
    expect(receive).not.toHaveBeenCalled();
  });
  it("invalidates on observation error, but not an old read error after a newer event", async () => {
    const initial = deferred<AudioStatusSnapshot>();
    mocks.listen.mockResolvedValue(vi.fn());
    mocks.invoke.mockReturnValue(initial.promise);
    const failed = vi.fn();
    const receive = vi.fn();
    const stop = observeAudioStatus(receive, failed);
    await settle();
    mocks.listen.mock.calls[0][1]({ payload: value(3) });
    initial.reject(new Error("old read failed"));
    await settle();
    expect(failed).not.toHaveBeenCalled();
    stop();
    mocks.listen.mockRejectedValue(new Error("no event bridge"));
    observeAudioStatus(receive, failed);
    await settle();
    expect(failed).toHaveBeenCalledOnce();
  });
  it("does not restore an old initial reply after an invalid event", async () => {
    const initial = deferred<AudioStatusSnapshot>();
    mocks.listen.mockResolvedValue(vi.fn());
    mocks.invoke.mockReturnValue(initial.promise);
    const failed = vi.fn();
    const receive = vi.fn();
    const stop = observeAudioStatus(receive, failed);
    await settle();
    mocks.listen.mock.calls[0][1]({ payload: value(Number.NaN) });
    initial.resolve(value(1));
    await settle();
    expect(failed).toHaveBeenCalledOnce();
    expect(receive).not.toHaveBeenCalled();
    mocks.listen.mock.calls[0][1]({ payload: value(2) });
    expect(receive).toHaveBeenCalledWith(value(2));
    stop();
  });
});

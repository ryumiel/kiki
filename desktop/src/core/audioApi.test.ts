import { expect, it, vi } from "vitest";
import {
  setOutputDevice,
  startAudioCapture,
  stopAudioCapture,
} from "./audioApi";

const { invokeCommand } = vi.hoisted(() => ({ invokeCommand: vi.fn() }));
vi.mock("./invoke", () => ({ invokeCommand }));

it("submits output selections in order even when the first invoke is pending or fails", async () => {
  let failFirst: (error: Error) => void = () => {
    throw new Error("First selection was not submitted");
  };
  const pending = new Promise<void>((_resolve, reject) => {
    failFirst = reject;
  });
  invokeCommand.mockReturnValueOnce(pending).mockResolvedValueOnce(undefined);

  const first = setOutputDevice("first");
  const rejected = expect(first).rejects.toThrow("Unavailable");
  const second = setOutputDevice("second");
  await Promise.resolve();

  expect(invokeCommand.mock.calls).toEqual([
    ["set_output_device", { deviceName: "first" }],
  ]);
  failFirst(new Error("Unavailable"));
  await rejected;
  await second;
  expect(invokeCommand.mock.calls).toEqual([
    ["set_output_device", { deviceName: "first" }],
    ["set_output_device", { deviceName: "second" }],
  ]);
});

it("submits a capture stop after the earlier start completes", async () => {
  invokeCommand.mockClear();
  let finishStart: () => void = () => {
    throw new Error("Start was not submitted");
  };
  const pending = new Promise<void>((resolve) => {
    finishStart = resolve;
  });
  invokeCommand.mockReturnValueOnce(pending).mockResolvedValueOnce(undefined);

  const start = startAudioCapture("input");
  const stop = stopAudioCapture();
  await Promise.resolve();
  expect(invokeCommand.mock.calls).toEqual([
    ["start_audio_capture", { deviceName: "input" }],
  ]);
  finishStart();
  await Promise.all([start, stop]);
  expect(invokeCommand.mock.calls).toEqual([
    ["start_audio_capture", { deviceName: "input" }],
    ["stop_audio_capture"],
  ]);
});

import { expect, it, vi } from "vitest";
import { setOutputDevice } from "./audioApi";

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

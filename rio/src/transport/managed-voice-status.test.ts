import { expect, it, vi } from "vitest";
import { managedVoiceStatus } from "./managed-voice-status";

const launch = "12345678-1234-5678-9abc-123456789abc";

it("reports only transitions for a specific managed provider launch", () => {
  const write = vi.fn();
  const update = managedVoiceStatus(launch, "grok", write);
  if (!update) throw new Error("expected a managed Grok launch");

  update("starting");
  update("starting");
  update("waiting_for_audio");
  update("ready");
  update("waiting_for_audio");
  expect(write.mock.calls.map(([line]) => line)).toEqual(
    ["starting", "waiting_for_audio", "ready", "waiting_for_audio"].map(
      (state) => `KIKI_RIO_VOICE ${launch} grok ${state}\n`,
    ),
  );
  expect(managedVoiceStatus(undefined, "grok", write)).toBeNull();
  expect(managedVoiceStatus("bad\nlaunch", "grok", write)).toBeNull();
  expect(managedVoiceStatus(launch, "deterministic", write)).toBeNull();
});

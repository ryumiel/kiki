import { expect, it, vi } from "vitest";
import { RoleAudioPrefetch } from "./role-audio-prefetch";

const settle = async () => {
  await Promise.resolve();
  await Promise.resolve();
  await Promise.resolve();
};
it("synthesizes complete phrases early and joins contiguous final audio without duplicating text", async () => {
  const synthesize = vi.fn(
    async (_text: string, _slow: boolean, _signal: AbortSignal) =>
      Buffer.alloc(960, 1),
  );
  const p = new RoleAudioPrefetch({ synthesize }, new AbortController().signal);
  const first = "Gunfighter One One, Navy Fallon Tower. ";
  p.update(first, false);
  await settle();
  expect(synthesize).toHaveBeenCalledTimes(1);
  p.update(first + "Wind three zero zero at eight knots. ", false);
  p.finish(
    first +
      "Wind three zero zero at eight knots. Runway Three One Left, cleared for takeoff.",
    false,
  );
  const chunks: Buffer[] = [];
  for await (const pcm of p.audio()) chunks.push(pcm);
  expect(chunks.length).toBeGreaterThan(1);
  expect(await p.totalSamples()).toBe(chunks.length * 480);
  expect(synthesize.mock.calls.map((c) => c[0]).join(" ")).toBe(
    first +
      "Wind three zero zero at eight knots. Runway Three One Left, cleared for takeoff.",
  );
});
it("rejects rewritten prefix or changed speed before final reuse", () => {
  const voice = { synthesize: vi.fn(async () => Buffer.alloc(960)) };
  const p = new RoleAudioPrefetch(voice, new AbortController().signal);
  p.update("Gunfighter One One", false);
  expect(p.matches("Hornet One One", false)).toBe(false);
  expect(p.matches("Gunfighter One One", true)).toBe(false);
  p.update("Hornet One One", false);
  expect(() => p.finish("Hornet One One", false)).toThrow(
    "ROLE_PREFIX_INVALID",
  );
});
it("bounds phrase requests and stops local work after cancellation or synthesis failure", async () => {
  const voice = {
    synthesize: vi.fn(async () => {
      throw new Error("unavailable");
    }),
  };
  const p = new RoleAudioPrefetch(voice, new AbortController().signal);
  p.update(
    "A long first sentence with a complete phrase. Another long sentence with another complete phrase. ",
    false,
  );
  p.finish(
    "A long first sentence with a complete phrase. Another long sentence with another complete phrase. Last sentence.",
    false,
  );
  await expect(p.totalSamples()).rejects.toThrow("unavailable");
  expect(voice.synthesize).toHaveBeenCalledTimes(1);
  const otherVoice = { synthesize: vi.fn(async () => Buffer.alloc(960)) };
  const canceled = new RoleAudioPrefetch(
    otherVoice,
    new AbortController().signal,
  );
  canceled.update("A long first sentence with a complete phrase.", false);
  canceled.cancel();
  await settle();
  expect(otherVoice.synthesize).not.toHaveBeenCalled();
});

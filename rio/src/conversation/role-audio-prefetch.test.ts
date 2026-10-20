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
  expect(synthesize).toHaveBeenCalled();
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
it("streams a ready first clause before finalization and waits for later chunks", async () => {
  const synthesize = vi.fn(async (_text: string) => Buffer.alloc(960, 1));
  const p = new RoleAudioPrefetch({ synthesize }, new AbortController().signal);
  p.update("Gunfighter One One,", false);
  const first = await p.firstPhrase();
  expect(first.text).toBe("Gunfighter One One,");
  const iterator = p.phrases();
  expect((await iterator.next()).value).toMatchObject({
    text: "Gunfighter One One,",
  });
  let settled = false;
  const next = iterator.next().then((value) => {
    settled = true;
    return value;
  });
  await settle();
  expect(settled).toBe(false);
  p.finish("Gunfighter One One, cleared for takeoff.", false);
  expect((await next).value).toMatchObject({ text: "cleared for takeoff." });
  expect((await iterator.next()).done).toBe(true);
});
it("cancel wakes phrase, finalization and synthesis waits immediately", async () => {
  const voice = { synthesize: vi.fn(() => new Promise<Buffer>(() => {})) };
  const p = new RoleAudioPrefetch(voice, new AbortController().signal);
  const first = p.firstPhrase();
  const total = p.totalSamples();
  const iterator = p.phrases();
  const next = iterator.next();
  const assertions = [
    expect(first).rejects.toThrow("ROLE_AUDIO_CANCELLED"),
    expect(total).rejects.toThrow("ROLE_AUDIO_CANCELLED"),
    expect(next).rejects.toThrow("ROLE_AUDIO_CANCELLED"),
  ];
  p.cancel();
  await Promise.all(assertions);
  const pending = new RoleAudioPrefetch(voice, new AbortController().signal);
  pending.update("Gunfighter One One,", false);
  const ready = pending.firstPhrase();
  const rejected = expect(ready).rejects.toThrow("ROLE_AUDIO_CANCELLED");
  pending.cancel();
  await rejected;
});

it.each([
  ",",
  ";",
  ":",
])("synthesizes a short first clause at %s before finalization", async (separator) => {
  const synthesize = vi.fn(async (_text: string) => Buffer.alloc(960));
  const p = new RoleAudioPrefetch({ synthesize }, new AbortController().signal);
  const first = `Hornet One One${separator}`;
  p.update(first, false);
  await settle();
  expect(synthesize.mock.calls.map((call) => call[0])).toEqual([first]);
  expect((await p.firstPhrase()).text).toBe(first);
  const final = `${first} Navy Fallon Tower, cleared for takeoff.`;
  p.finish(final, false);
  const phrases = [];
  for await (const phrase of p.phrases()) phrases.push(phrase.text);
  expect(phrases).toEqual([first, "Navy Fallon Tower, cleared for takeoff."]);
  expect(phrases.join(" ")).toBe(final);
});
it.each([
  "Hornet,",
  "Hornet One,",
  "Frequency 360.2",
  "Frequency 360,2",
  "Frequency 360;2",
  "Frequency 360:2",
  "Frequency abc,2",
])("does not split tiny fragments or digit-adjacent punctuation: %s", async (text) => {
  const synthesize = vi.fn(async () => Buffer.alloc(960));
  const p = new RoleAudioPrefetch({ synthesize }, new AbortController().signal);
  p.update(text, false);
  await settle();
  expect(synthesize).not.toHaveBeenCalled();
  p.finish(text, false);
  expect((await p.firstPhrase()).text).toBe(text);
  expect(synthesize).toHaveBeenCalledTimes(1);
});
it("keeps later clause boundaries and the six-request budget", async () => {
  const synthesize = vi.fn(async (_text: string) => Buffer.alloc(960));
  const p = new RoleAudioPrefetch({ synthesize }, new AbortController().signal);
  const first = "Hornet One One,";
  p.update(first + " Navy Fallon Tower,", false);
  await settle();
  expect(synthesize.mock.calls.map((call) => call[0])).toEqual([first]);
  const final =
    first +
    " Navy Fallon Tower, cleared for takeoff. " +
    "Another complete sentence follows. ".repeat(10).trim();
  p.finish(final, false);
  const phrases = [];
  for await (const phrase of p.phrases()) phrases.push(phrase.text);
  expect(phrases).toHaveLength(6);
  expect(phrases[1]).toBe("Navy Fallon Tower, cleared for takeoff.");
  expect(phrases.join(" ")).toBe(final);
  expect(synthesize).toHaveBeenCalledTimes(6);
});
it("cancels a short first clause in flight and never starts queued synthesis", async () => {
  let resolve!: (value: Buffer) => void;
  let signal!: AbortSignal;
  const synthesize = vi.fn(
    (_text: string, _slow: boolean, received: AbortSignal) => {
      signal = received;
      return new Promise<Buffer>((done) => {
        resolve = done;
      });
    },
  );
  const p = new RoleAudioPrefetch({ synthesize }, new AbortController().signal);
  const final =
    "Hornet One One, Navy Fallon Tower. Runway Three One Left, cleared for takeoff.";
  p.update(final, false);
  p.finish(final, false);
  await settle();
  expect(synthesize).toHaveBeenCalledTimes(1);
  const first = p.firstPhrase();
  const rejected = expect(first).rejects.toThrow("ROLE_AUDIO_CANCELLED");
  p.cancel();
  expect(signal.aborted).toBe(true);
  await rejected;
  resolve(Buffer.alloc(960));
  await settle();
  await expect(p.totalSamples()).rejects.toThrow("ROLE_AUDIO_CANCELLED");
  expect(synthesize).toHaveBeenCalledTimes(1);
});

it("accepts a twelve-character first clause at the existing punctuation minimum", async () => {
  const synthesize = vi.fn(async (_text: string) => Buffer.alloc(960));
  const p = new RoleAudioPrefetch({ synthesize }, new AbortController().signal);
  p.update("Hornet One A,", false);
  await settle();
  expect(synthesize.mock.calls.map((call) => call[0])).toEqual([
    "Hornet One A,",
  ]);
  p.cancel();
});

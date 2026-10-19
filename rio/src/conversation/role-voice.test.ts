import { createServer } from "node:http";
import { afterEach, expect, it, vi } from "vitest";
import { decodeRoleWav, MlxRoleVoiceProvider } from "./role-voice";

const cleanup: Array<() => Promise<void>> = [];
afterEach(async () => {
  for (const close of cleanup.splice(0)) await close();
});
function wav(rate = 24000, pcm: Buffer = Buffer.alloc(960, 4)) {
  const b = Buffer.alloc(44 + pcm.length);
  b.write("RIFF");
  b.writeUInt32LE(b.length - 8, 4);
  b.write("WAVEfmt ", 8);
  b.writeUInt32LE(16, 16);
  b.writeUInt16LE(1, 20);
  b.writeUInt16LE(1, 22);
  b.writeUInt32LE(rate, 24);
  b.writeUInt32LE(rate * 2, 28);
  b.writeUInt16LE(2, 32);
  b.writeUInt16LE(16, 34);
  b.write("data", 36);
  b.writeUInt32LE(pcm.length, 40);
  pcm.copy(b, 44);
  return b;
}
it("accepts only bounded mono24k PCM16 WAV", () => {
  expect(decodeRoleWav(wav())).toEqual(Buffer.alloc(960, 4));
  expect(() => decodeRoleWav(wav(22050))).toThrow("ROLE_VOICE_WAV_FORMAT");
  expect(() => decodeRoleWav(wav().subarray(0, 100))).toThrow(
    "ROLE_VOICE_WAV_INVALID",
  );
  const stereo = wav();
  stereo.writeUInt16LE(2, 22);
  expect(() => decodeRoleWav(stereo)).toThrow("ROLE_VOICE_WAV_FORMAT");
});
it("calls actual local MLX speech endpoint and fails closed without a substitute", async () => {
  const request = vi.fn();
  let fail = false;
  const server = createServer((req, res) => {
    let body = "";
    req.on("data", (b) => (body += b));
    req.on("end", () => {
      request(req.url, JSON.parse(body));
      res.writeHead(fail ? 503 : 200, { "content-type": "audio/wav" });
      res.end(fail ? "unavailable" : wav());
    });
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  cleanup.push(() => new Promise((resolve) => server.close(() => resolve())));
  const p = new MlxRoleVoiceProvider(
    `http://127.0.0.1:${(server.address() as { port: number }).port}`,
  );
  expect(
    await p.synthesize(
      "Runway Three One Left",
      false,
      new AbortController().signal,
    ),
  ).toEqual(Buffer.alloc(960, 4));
  expect(request).toHaveBeenCalledWith(
    "/v1/audio/speech",
    expect.objectContaining({
      voice: "am_adam",
      model: "mlx-community/Kokoro-82M-bf16",
      response_format: "wav",
      stream: false,
    }),
  );
  fail = true;
  await expect(
    p.synthesize("Say again", false, new AbortController().signal),
  ).rejects.toThrow("ROLE_VOICE_UNAVAILABLE");
  const c = new AbortController();
  c.abort();
  await expect(p.synthesize("Cancelled", false, c.signal)).rejects.toThrow();
  expect(request).toHaveBeenCalledTimes(2);
});
it("rejects remote voice endpoints", () => {
  expect(() => new MlxRoleVoiceProvider("https://example.com")).toThrow(
    "ROLE_VOICE_LOCAL_REQUIRED",
  );
});

function samples(milliseconds: number, amplitude = 0): Buffer {
  const pcm = Buffer.alloc(milliseconds * 24 * 2);
  for (let offset = 0; offset < pcm.length; offset += 2)
    pcm.writeInt16LE(amplitude, offset);
  return pcm;
}
async function synthesizePcm(pcm: Buffer): Promise<Buffer> {
  const server = createServer((_req, res) => {
    res.writeHead(200, { "content-type": "audio/wav" });
    res.end(wav(24000, pcm));
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  cleanup.push(() => new Promise((resolve) => server.close(() => resolve())));
  return new MlxRoleVoiceProvider(
    `http://127.0.0.1:${(server.address() as { port: number }).port}`,
  ).synthesize("Gunfighter One One", false, new AbortController().signal);
}
it("removes initial near-zero padding while preserving 40 ms before quiet onset", async () => {
  const speech = Buffer.concat([samples(30, -9), samples(80, 1000)]);
  const pcm = Buffer.concat([samples(300, 8), speech]);
  expect(await synthesizePcm(pcm)).toEqual(pcm.subarray(260 * 24 * 2));
});
it("preserves quiet consonants and internal and trailing pauses", async () => {
  const speech = Buffer.concat([
    samples(70, 9),
    samples(80, 1000),
    samples(200),
    samples(40, -2000),
    samples(100),
  ]);
  const pcm = Buffer.concat([samples(200), speech]);
  expect(await synthesizePcm(pcm)).toEqual(
    Buffer.concat([samples(40), speech]),
  );
});
it("bounds removal at 300 ms even when initial padding is much longer", async () => {
  const pcm = Buffer.concat([samples(900), samples(100, 200)]);
  expect(await synthesizePcm(pcm)).toEqual(pcm.subarray(300 * 24 * 2));
});
it("retains short starts, speech already in progress, and entirely silent output", async () => {
  for (const pcm of [
    Buffer.concat([samples(30), samples(100, 100)]),
    samples(100, -9),
    samples(900),
    samples(900, 8),
  ])
    expect(await synthesizePcm(pcm)).toEqual(pcm);
});
it("keeps trimming aligned to complete PCM16 samples", async () => {
  const pcm = Buffer.concat([samples(300), samples(100, 100)]);
  pcm.writeInt16LE(-9, 300 * 24 * 2 - 2);
  const result = await synthesizePcm(pcm);
  expect(result).toEqual(pcm.subarray((300 * 24 - 1 - 40 * 24) * 2));
  expect(result.length % 2).toBe(0);
});

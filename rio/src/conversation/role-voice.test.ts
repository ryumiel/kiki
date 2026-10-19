import { createServer } from "node:http";
import { afterEach, expect, it, vi } from "vitest";
import { decodeRoleWav, MlxRoleVoiceProvider } from "./role-voice";

const cleanup: Array<() => Promise<void>> = [];
afterEach(async () => {
  for (const close of cleanup.splice(0)) await close();
});
function wav(rate = 24000) {
  const b = Buffer.alloc(44 + 960);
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
  b.writeUInt32LE(960, 40);
  b.fill(4, 44);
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

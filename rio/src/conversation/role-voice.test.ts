import { createServer } from "node:http";
import { afterEach, expect, it, vi } from "vitest";
import { decodeRoleWav, MlxRoleVoiceProvider } from "./role-voice";

const logger = vi.hoisted(() => ({ debug: vi.fn(), warn: vi.fn() }));
vi.mock("../logging", () => ({ createLogger: () => logger }));

const cleanup: Array<() => Promise<void>> = [];
afterEach(async () => {
  for (const close of cleanup.splice(0)) await close();
  vi.unstubAllGlobals();
  logger.debug.mockReset();
  logger.warn.mockReset();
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

function mockSpeech(pcm = Buffer.alloc(960, 4)) {
  const request = vi.fn(async () => new Response(wav(24000, pcm)));
  vi.stubGlobal("fetch", request);
  return request;
}
const liveSignal = () => new AbortController().signal;
it("reuses only exact text and speed within one immutable voice identity", async () => {
  const request = mockSpeech();
  const p = new MlxRoleVoiceProvider();
  await p.synthesize("Heading zero four zero.", false, liveSignal());
  await p.synthesize("Heading zero four zero.", false, liveSignal());
  expect(request).toHaveBeenCalledTimes(1);
  for (const [text, slow] of [
    ["Heading zero four zero.", true],
    ["Heading zero four zero", false],
    ["heading zero four zero.", false],
    [" Heading zero four zero.", false],
    ["Heading zero five zero.", false],
  ] as const)
    await p.synthesize(text, slow, liveSignal());
  for (const other of [
    new MlxRoleVoiceProvider("http://localhost:21003"),
    new MlxRoleVoiceProvider(undefined, "another-model"),
    new MlxRoleVoiceProvider(undefined, undefined, "another-voice"),
  ])
    await other.synthesize("Heading zero four zero.", false, liveSignal());
  expect(request).toHaveBeenCalledTimes(9);
});
it("returns isolated copies of successful trimmed PCM on misses and hits", async () => {
  const pcm = Buffer.concat([samples(300), samples(100, 100)]);
  const request = mockSpeech(pcm);
  const p = new MlxRoleVoiceProvider();
  const expected = pcm.subarray(260 * 24 * 2);
  const first = await p.synthesize("One", false, liveSignal());
  expect(first).toEqual(expected);
  first.fill(127);
  const second = await p.synthesize("One", false, liveSignal());
  expect(second).toEqual(expected);
  second.fill(255);
  expect(await p.synthesize("One", false, liveSignal())).toEqual(expected);
  expect(request).toHaveBeenCalledTimes(1);
});
it("rejects already aborted hits and misses without touching the cache", async () => {
  const request = mockSpeech();
  const p = new MlxRoleVoiceProvider();
  await p.synthesize("Cached", false, liveSignal());
  const c = new AbortController();
  c.abort();
  await expect(p.synthesize("Cached", false, c.signal)).rejects.toThrow();
  await expect(p.synthesize("Absent", false, c.signal)).rejects.toThrow();
  expect(request).toHaveBeenCalledTimes(1);
  await p.synthesize("Absent", false, liveSignal());
  expect(request).toHaveBeenCalledTimes(2);
});
it("does not retain HTTP failures, invalid WAVs, or canceled completed responses", async () => {
  const request = mockSpeech();
  const p = new MlxRoleVoiceProvider();
  request.mockImplementationOnce(
    async () => new Response("failure", { status: 503 }),
  );
  await expect(p.synthesize("One", false, liveSignal())).rejects.toThrow(
    "ROLE_VOICE_UNAVAILABLE",
  );
  request.mockImplementationOnce(async () => new Response("invalid"));
  await expect(p.synthesize("One", false, liveSignal())).rejects.toThrow(
    "ROLE_VOICE_WAV_INVALID",
  );
  const c = new AbortController();
  request.mockImplementationOnce(async () => {
    c.abort();
    return new Response(wav());
  });
  await expect(p.synthesize("One", false, c.signal)).rejects.toThrow();
  await p.synthesize("One", false, liveSignal());
  await p.synthesize("One", false, liveSignal());
  expect(request).toHaveBeenCalledTimes(4);
});
it("keeps in-flight requests independent so one cancellation cannot poison another", async () => {
  let finish!: (value: Response) => void;
  const request = mockSpeech();
  request.mockImplementationOnce(
    () =>
      new Promise<Response>((resolve) => {
        finish = resolve;
      }),
  );
  const p = new MlxRoleVoiceProvider();
  const c = new AbortController();
  const first = p.synthesize("One", false, c.signal);
  const second = await p.synthesize("One", false, liveSignal());
  c.abort();
  finish(new Response(wav()));
  await expect(first).rejects.toThrow();
  expect(await p.synthesize("One", false, liveSignal())).toEqual(second);
  expect(request).toHaveBeenCalledTimes(2);
});
it("evicts least-recently-used entries at the 64 entry bound", async () => {
  const request = mockSpeech();
  const p = new MlxRoleVoiceProvider();
  for (let i = 0; i < 64; i++)
    await p.synthesize(`Phrase ${i}`, false, liveSignal());
  await p.synthesize("Phrase 0", false, liveSignal());
  await p.synthesize("Phrase 64", false, liveSignal());
  await p.synthesize("Phrase 0", false, liveSignal());
  expect(request).toHaveBeenCalledTimes(65);
  await p.synthesize("Phrase 1", false, liveSignal());
  expect(request).toHaveBeenCalledTimes(66);
});
it("evicts by the 8 MiB byte bound before the entry limit", async () => {
  const request = mockSpeech(Buffer.alloc(2_880_000, 4));
  const p = new MlxRoleVoiceProvider();
  for (const text of ["One", "Two", "Three", "Two", "Three"])
    await p.synthesize(text, false, liveSignal());
  expect(request).toHaveBeenCalledTimes(3);
  await p.synthesize("One", false, liveSignal());
  expect(request).toHaveBeenCalledTimes(4);
});

it("accounts for concurrent successful duplicate misses only once", async () => {
  const pcm = Buffer.alloc(2_880_000, 4);
  let finish!: (value: Response) => void;
  const request = mockSpeech(pcm);
  request.mockImplementationOnce(
    () =>
      new Promise<Response>((resolve) => {
        finish = resolve;
      }),
  );
  const p = new MlxRoleVoiceProvider();
  const first = p.synthesize("One", false, liveSignal());
  await p.synthesize("One", false, liveSignal());
  finish(new Response(wav(24000, pcm)));
  await first;
  await p.synthesize("Two", false, liveSignal());
  await p.synthesize("One", false, liveSignal());
  expect(request).toHaveBeenCalledTimes(3);
});

it("contains logging exceptions and logs only cache metadata", async () => {
  const request = mockSpeech();
  const p = new MlxRoleVoiceProvider();
  logger.debug.mockImplementation(() => {
    throw new Error("observer");
  });
  await p.synthesize("Private callsign", false, liveSignal());
  await p.synthesize("Private callsign", false, liveSignal());
  expect(request).toHaveBeenCalledTimes(1);
  expect(logger.debug.mock.calls[0]).toEqual([
    {
      cacheHit: false,
      entries: 0,
      cachedBytes: 0,
      synthesisMs: expect.any(Number),
    },
    "Role voice synthesis",
  ]);
  expect(JSON.stringify(logger.debug.mock.calls)).not.toContain(
    "Private callsign",
  );
});
it("rechecks cancellation after metadata observers before cache insertion or reuse", async () => {
  const request = mockSpeech();
  const p = new MlxRoleVoiceProvider();
  const miss = new AbortController();
  logger.debug.mockImplementationOnce(() => miss.abort());
  await expect(p.synthesize("One", false, miss.signal)).rejects.toThrow(
    "ROLE_VOICE_CANCELLED",
  );
  await p.synthesize("One", false, liveSignal());
  const hit = new AbortController();
  logger.debug.mockImplementationOnce(() => hit.abort());
  await expect(p.synthesize("One", false, hit.signal)).rejects.toThrow(
    "ROLE_VOICE_CANCELLED",
  );
  await p.synthesize("One", false, liveSignal());
  expect(request).toHaveBeenCalledTimes(2);
});

it("reports bounded actionable MLX root causes without request contents", async () => {
  const failure = new TypeError("SECRET URL and transcript", {
    cause: { code: "ECONNREFUSED" },
  });
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => {
      throw failure;
    }),
  );
  await expect(
    new MlxRoleVoiceProvider().synthesize(
      "PRIVATE learner",
      false,
      liveSignal(),
    ),
  ).rejects.toBe(failure);
  expect(logger.warn).toHaveBeenCalledWith(
    {
      service: "role_voice_mlx",
      stage: "synthesis",
      reason: "connection_refused",
      recovery: expect.stringContaining("MLX Audio"),
    },
    "Role voice synthesis failed",
  );
  expect(JSON.stringify(logger.warn.mock.calls)).not.toContain("SECRET");
  expect(JSON.stringify(logger.warn.mock.calls)).not.toContain("PRIVATE");
});
it("does not report intentional MLX cancellation as service failure", async () => {
  const controller = new AbortController();
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => {
      controller.abort();
      throw new Error("secret");
    }),
  );
  await expect(
    new MlxRoleVoiceProvider().synthesize("One", false, controller.signal),
  ).rejects.toThrow();
  expect(logger.warn).not.toHaveBeenCalled();
});

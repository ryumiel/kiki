export interface RoleVoiceProvider {
  synthesize(text: string, slow: boolean, signal: AbortSignal): Promise<Buffer>;
}
/** MLX Audio server adapter. No remote fallback or voice substitution. */
export class MlxRoleVoiceProvider implements RoleVoiceProvider {
  constructor(
    private readonly endpoint = process.env.RIO_ROLE_VOICE_URL ??
      "http://127.0.0.1:21003",
    private readonly model = process.env.RIO_ROLE_VOICE_MODEL ??
      "mlx-community/Kokoro-82M-bf16",
    private readonly voice = process.env.RIO_ROLE_VOICE ?? "am_adam",
  ) {
    const url = new URL(endpoint);
    if (
      url.protocol !== "http:" ||
      !["127.0.0.1", "localhost", "[::1]"].includes(url.hostname) ||
      url.username ||
      url.password ||
      url.search ||
      url.hash
    )
      throw new Error("ROLE_VOICE_LOCAL_REQUIRED");
  }
  async synthesize(
    text: string,
    slow: boolean,
    signal: AbortSignal,
  ): Promise<Buffer> {
    if (!text.trim() || text.length > 1600)
      throw new Error("ROLE_VOICE_INPUT_INVALID");
    const response = await fetch(
      `${this.endpoint.replace(/\/$/, "")}/v1/audio/speech`,
      {
        method: "POST",
        signal: AbortSignal.any([signal, AbortSignal.timeout(30000)]),
        redirect: "error",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          model: this.model,
          voice: this.voice,
          input: text,
          response_format: "wav",
          speed: slow ? 0.8 : 1,
          stream: false,
        }),
      },
    );
    if (!response.ok || !response.body)
      throw new Error("ROLE_VOICE_UNAVAILABLE");
    const reader = response.body.getReader();
    const chunks: Buffer[] = [];
    let size = 0;
    try {
      while (true) {
        const { done, value } = await reader.read();
        if (done) break;
        size += value.length;
        if (size > 5_760_044) throw new Error("ROLE_VOICE_TOO_LARGE");
        chunks.push(Buffer.from(value));
      }
    } finally {
      await reader.cancel();
    }
    if (signal.aborted) throw new Error("ROLE_VOICE_CANCELLED");
    return trimInitialPadding(decodeRoleWav(Buffer.concat(chunks)));
  }
}
export function decodeRoleWav(wav: Buffer): Buffer {
  if (
    wav.length < 44 ||
    wav.toString("ascii", 0, 4) !== "RIFF" ||
    wav.toString("ascii", 8, 12) !== "WAVE" ||
    wav.readUInt32LE(4) !== wav.length - 8
  )
    throw new Error("ROLE_VOICE_WAV_INVALID");
  let format = false;
  let pcm: Buffer | null = null;
  let rate = 0;
  for (let offset = 12; offset + 8 <= wav.length; ) {
    const length = wav.readUInt32LE(offset + 4);
    const start = offset + 8;
    if (start + length > wav.length) throw new Error("ROLE_VOICE_WAV_INVALID");
    const id = wav.toString("ascii", offset, offset + 4);
    if (id === "fmt ") {
      if (
        format ||
        length < 16 ||
        wav.readUInt16LE(start) !== 1 ||
        wav.readUInt16LE(start + 2) !== 1 ||
        wav.readUInt16LE(start + 14) !== 16
      )
        throw new Error("ROLE_VOICE_WAV_FORMAT");
      rate = wav.readUInt32LE(start + 4);
      format = true;
    }
    if (id === "data") {
      if (pcm || length % 2) throw new Error("ROLE_VOICE_WAV_INVALID");
      pcm = wav.subarray(start, start + length);
    }
    offset = start + length + (length % 2);
  }
  if (!format || !pcm?.length || rate !== 24000 || pcm.length > 2_880_000)
    throw new Error("ROLE_VOICE_WAV_FORMAT");
  return Buffer.from(pcm);
}

/**
 * Remove only contiguous near-zero padding from the start of a synthesis result.
 * Keep 40 ms before even very quiet onset (about -72 dBFS), remove at most 300 ms,
 * and leave entirely silent output untouched. Internal pauses are never scanned
 * for removal. This is conservative padding removal, not speech detection.
 */
function trimInitialPadding(pcm: Buffer): Buffer {
  const protectedSamples = 24_000 * 0.04;
  const maximumTrimSamples = 24_000 * 0.3;
  for (let offset = 0; offset < pcm.length; offset += 2) {
    if (Math.abs(pcm.readInt16LE(offset)) <= 8) continue;
    const trimSamples = Math.min(
      maximumTrimSamples,
      Math.max(0, offset / 2 - protectedSamples),
    );
    return trimSamples ? pcm.subarray(trimSamples * 2) : pcm;
  }
  return pcm;
}

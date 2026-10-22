import { performance } from "node:perf_hooks";
import { createLogger } from "../logging";

const log = createLogger("rio:role-voice");
const CACHE_MAX_ENTRIES = 64;
const CACHE_MAX_BYTES = 8 * 1024 * 1024;

export interface RoleVoiceProvider {
  synthesize(text: string, slow: boolean, signal: AbortSignal): Promise<Buffer>;
}
/** MLX Audio server adapter. No remote fallback or voice substitution. */
export class MlxRoleVoiceProvider implements RoleVoiceProvider {
  // Instance-local identity includes immutable endpoint, model and voice. Only
  // completed PCM is shared; in-flight work retains its caller's cancellation.
  private readonly cache = new Map<string, { pcm: Buffer; bytes: number }>();
  private cachedBytes = 0;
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
    if (signal.aborted) throw new Error("ROLE_VOICE_CANCELLED");
    try {
      const started = performance.now();
      const key = JSON.stringify([text, slow]);
      const cached = this.cache.get(key);
      if (cached) {
        this.logSynthesis({
          cacheHit: true,
          entries: this.cache.size,
          cachedBytes: this.cachedBytes,
          synthesisMs: performance.now() - started,
        });
        if (signal.aborted) throw new Error("ROLE_VOICE_CANCELLED");
        this.cache.delete(key);
        this.cache.set(key, cached);
        return Buffer.from(cached.pcm);
      }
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
      const pcm = trimInitialPadding(decodeRoleWav(Buffer.concat(chunks)));
      if (signal.aborted) throw new Error("ROLE_VOICE_CANCELLED");
      this.logSynthesis({
        cacheHit: false,
        entries: this.cache.size,
        cachedBytes: this.cachedBytes,
        synthesisMs: performance.now() - started,
      });
      if (signal.aborted) throw new Error("ROLE_VOICE_CANCELLED");
      const bytes = pcm.length + Buffer.byteLength(key);
      // A concurrent identical miss may have finished first. Replace it without
      // counting its bytes twice, and keep the completed result most recent.
      const previous = this.cache.get(key);
      if (previous) {
        this.cachedBytes -= previous.bytes;
        this.cache.delete(key);
      }
      if (bytes <= CACHE_MAX_BYTES) {
        while (
          this.cache.size >= CACHE_MAX_ENTRIES ||
          this.cachedBytes + bytes > CACHE_MAX_BYTES
        ) {
          const oldest = this.cache.entries().next().value;
          if (!oldest) break;
          this.cachedBytes -= oldest[1].bytes;
          this.cache.delete(oldest[0]);
        }
        this.cache.set(key, { pcm: Buffer.from(pcm), bytes });
        this.cachedBytes += bytes;
      }
      return pcm;
    } catch (error) {
      if (!signal.aborted) {
        let reason = "synthesis_failed";
        const failure = error as {
          name?: unknown;
          message?: unknown;
          cause?: { code?: unknown };
        };
        if (failure?.cause?.code === "ECONNREFUSED")
          reason = "connection_refused";
        else if (failure?.cause?.code === "ECONNRESET")
          reason = "connection_reset";
        else if (failure?.name === "TimeoutError") reason = "timeout";
        else if (failure?.message === "ROLE_VOICE_UNAVAILABLE")
          reason = "http_unavailable";
        else if (failure?.message === "ROLE_VOICE_TOO_LARGE")
          reason = "audio_too_large";
        else if (
          ["ROLE_VOICE_WAV_FORMAT", "ROLE_VOICE_WAV_INVALID"].includes(
            String(failure?.message),
          )
        )
          reason = "invalid_audio";
        try {
          log.warn(
            {
              service: "role_voice_mlx",
              stage: "synthesis",
              reason,
              recovery:
                "Start or restart the configured local MLX Audio service, verify speech synthesis, then start Training again.",
            },
            "Role voice synthesis failed",
          );
        } catch {
          /* Diagnostics must not affect playback or cancellation. */
        }
      }
      throw error;
    }
  }
  private logSynthesis(metadata: {
    cacheHit: boolean;
    entries: number;
    cachedBytes: number;
    synthesisMs: number;
  }): void {
    try {
      log.debug(metadata, "Role voice synthesis");
    } catch {
      // Observability must not change synthesis or cancellation behavior.
    }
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

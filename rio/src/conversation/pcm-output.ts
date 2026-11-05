import { createLogger } from "../logging";

const log = createLogger("rio:pcm-output");
const SAMPLE_RATE = 24000;
const BYTES_PER_MS = (SAMPLE_RATE * 2) / 1000;
const FRAME_BYTES = 960;
const MAX_PREBUFFER_MS = 2000;
const DEFAULT_PREBUFFER_MS = 500;

/** Local startup policy only; native playback and the media wire are unchanged. */
export function pcmPrebufferMs(value: string | undefined): number {
  if (value === undefined) return DEFAULT_PREBUFFER_MS;
  if (!/^\d+$/.test(value))
    throw new RangeError(
      "RIO_AUDIO_PREBUFFER_MS must be an integer from 0 to 2000",
    );
  return validatePrebufferMs(Number(value));
}

function validatePrebufferMs(value: number): number {
  if (!Number.isInteger(value) || value < 0 || value > MAX_PREBUFFER_MS)
    throw new RangeError(
      "RIO_AUDIO_PREBUFFER_MS must be an integer from 0 to 2000",
    );
  return value;
}

/** Request-keyed batching; a startup timer never owns another request's PCM. */
export interface PcmDeliverySink {
  begin(token: string): boolean;
  data(token: string, bytes: Buffer): void;
  final(token: string): void;
  abort(token: string, reason: "interrupted" | "incomplete"): void;
}

type ReleaseReason = "disabled" | "threshold" | "deadline" | "audio_final";
type Request = {
  token: string;
  remainder: Buffer;
  samples: number;
  submittedSamples: number;
  audioFinal: boolean;
  settled: boolean;
  admitted: boolean;
  createdAt: number;
  firstPcmAt: number | null;
  lastPcmAt: number | null;
  firstSubmissionAt: number | null;
  maxInputGapMs: number;
  held: Buffer;
  heldBytes: number;
  released: boolean;
  releasedAt: number | null;
  releaseReason: ReleaseReason | null;
  timer: ReturnType<typeof setTimeout> | null;
};

export class PcmOutput {
  private current: Request | null = null;
  private lastRequest = 0;
  private readonly prebufferMs: number;

  constructor(
    private readonly sink: PcmDeliverySink,
    prebufferMs = DEFAULT_PREBUFFER_MS,
  ) {
    this.prebufferMs = validatePrebufferMs(prebufferMs);
  }

  request(token: string): void {
    const request = Number(token);
    if (
      !Number.isSafeInteger(request) ||
      request <= this.lastRequest ||
      String(request) !== token
    )
      return;
    this.lastRequest = request;
    if (this.current && !this.current.settled)
      this.generationDone(this.current.token, "incomplete");
    this.current = {
      token,
      remainder: Buffer.alloc(0),
      samples: 0,
      submittedSamples: 0,
      audioFinal: false,
      settled: false,
      admitted: this.sink.begin(token),
      createdAt: performance.now(),
      firstPcmAt: null,
      lastPcmAt: null,
      firstSubmissionAt: null,
      maxInputGapMs: 0,
      held: Buffer.alloc(0),
      heldBytes: 0,
      released: false,
      releasedAt: null,
      releaseReason: null,
      timer: null,
    };
  }

  append(token: string, bytes: Buffer): void {
    const current = this.current;
    if (
      !current ||
      current.token !== token ||
      current.settled ||
      current.audioFinal ||
      !current.admitted ||
      !bytes.length ||
      bytes.length % 2 !== 0 ||
      !Number.isSafeInteger(current.samples + bytes.length / 2)
    )
      return;
    const now = performance.now();
    if (current.lastPcmAt !== null)
      current.maxInputGapMs = Math.max(
        current.maxInputGapMs,
        now - current.lastPcmAt,
      );
    current.lastPcmAt = now;
    current.samples += bytes.length / 2;
    if (current.firstPcmAt === null) {
      current.firstPcmAt = now;
      if (this.prebufferMs === 0) this.release(current, "disabled");
      else {
        current.held = Buffer.alloc(this.prebufferMs * BYTES_PER_MS);
        current.timer = setTimeout(() => {
          if (
            this.current === current &&
            !current.settled &&
            !current.audioFinal &&
            current.admitted
          )
            this.release(current, "deadline");
        }, this.prebufferMs);
        current.timer.unref?.();
      }
    }
    let offset = 0;
    if (!current.released) {
      const copied = Math.min(
        bytes.length,
        current.held.length - current.heldBytes,
      );
      bytes.copy(current.held, current.heldBytes, 0, copied);
      current.heldBytes += copied;
      offset = copied;
      if (current.heldBytes === current.held.length)
        this.release(current, "threshold");
    }
    if (current.released && offset < bytes.length)
      this.emit(current, bytes.subarray(offset));
  }

  private emit(current: Request, bytes: Buffer): void {
    const combined = current.remainder.length
      ? Buffer.concat([current.remainder, bytes])
      : bytes;
    let offset = 0;
    for (; offset + FRAME_BYTES <= combined.length; offset += FRAME_BYTES)
      this.submit(current, combined.subarray(offset, offset + FRAME_BYTES));
    current.remainder = Buffer.from(combined.subarray(offset));
  }

  private submit(current: Request, bytes: Buffer): void {
    if (current.firstSubmissionAt === null)
      current.firstSubmissionAt = performance.now();
    this.sink.data(current.token, bytes);
    current.submittedSamples += bytes.length / 2;
  }

  private clearTimer(current: Request): void {
    if (current.timer) clearTimeout(current.timer);
    current.timer = null;
  }

  private release(current: Request, reason: ReleaseReason): void {
    if (current.released) return;
    this.clearTimer(current);
    current.released = true;
    current.releasedAt = performance.now();
    current.releaseReason = reason;
    const held = current.held.subarray(0, current.heldBytes);
    current.held = Buffer.alloc(0);
    if (held.length) this.emit(current, held);
    // A deadline with less than one frame must still release playable PCM.
    if (current.remainder.length) {
      this.submit(current, current.remainder);
      current.remainder = Buffer.alloc(0);
    }
    this.report(current, "release");
  }

  finish(token: string): void {
    const current = this.current;
    if (
      !current ||
      current.token !== token ||
      current.settled ||
      current.audioFinal ||
      !current.admitted
    )
      return;
    this.release(current, "audio_final");
    if (current.remainder.length) this.submit(current, current.remainder);
    current.remainder = Buffer.alloc(0);
    current.audioFinal = true;
    this.sink.final(token);
  }

  generationDone(
    token: string,
    outcome: "completed" | "interrupted" | "incomplete",
  ): void {
    const current = this.current;
    if (!current || current.token !== token || current.settled) return;
    current.settled = true;
    this.clearTimer(current);
    if (current.admitted) {
      if (
        outcome !== "completed" ||
        (current.samples > 0 && !current.audioFinal)
      ) {
        current.remainder = Buffer.alloc(0);
        current.held = Buffer.alloc(0);
        this.sink.abort(
          token,
          outcome === "interrupted" ? "interrupted" : "incomplete",
        );
      } else if (!current.audioFinal) this.sink.final(token);
    }
    this.report(current, outcome);
  }

  private report(current: Request, phase: string): void {
    log.info(
      {
        token: current.token,
        phase,
        prebufferMs: this.prebufferMs,
        admitted: current.admitted,
        releaseReason: current.releaseReason,
        firstPcmMs:
          current.firstPcmAt === null
            ? null
            : current.firstPcmAt - current.createdAt,
        firstSubmissionMs:
          current.firstSubmissionAt === null
            ? null
            : current.firstSubmissionAt - current.createdAt,
        heldMs:
          current.firstPcmAt === null || current.releasedAt === null
            ? null
            : current.releasedAt - current.firstPcmAt,
        bufferedAudioMs: current.heldBytes / BYTES_PER_MS,
        maxInputGapMs: current.maxInputGapMs,
        sourceSamples: current.samples,
        submittedSamples: current.submittedSamples,
      },
      "PCM startup diagnostics",
    );
  }
}

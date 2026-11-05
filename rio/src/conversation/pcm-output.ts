/** Request-keyed batching for provider PCM; no anonymous reset can affect a successor. */
export interface PcmDeliverySink {
  begin(token: string): boolean;
  data(token: string, bytes: Buffer): void;
  final(token: string): void;
  abort(token: string, reason: "interrupted" | "incomplete"): void;
}

type Request = {
  token: string;
  remainder: Buffer;
  samples: number;
  audioFinal: boolean;
  settled: boolean;
  admitted: boolean;
};

export class PcmOutput {
  private current: Request | null = null;
  private lastRequest = 0;
  constructor(private readonly sink: PcmDeliverySink) {}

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
      audioFinal: false,
      settled: false,
      admitted: this.sink.begin(token),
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
    current.samples += bytes.length / 2;
    const combined = current.remainder.length
      ? Buffer.concat([current.remainder, bytes])
      : bytes;
    let offset = 0;
    for (; offset + 960 <= combined.length; offset += 960)
      this.sink.data(token, combined.subarray(offset, offset + 960));
    current.remainder = Buffer.from(combined.subarray(offset));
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
    if (current.remainder.length) this.sink.data(token, current.remainder);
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
    if (!current.admitted) return;
    if (
      outcome !== "completed" ||
      (current.samples > 0 && !current.audioFinal)
    ) {
      current.remainder = Buffer.alloc(0);
      this.sink.abort(
        token,
        outcome === "interrupted" ? "interrupted" : "incomplete",
      );
    } else if (!current.audioFinal) {
      this.sink.final(token);
    }
  }
}

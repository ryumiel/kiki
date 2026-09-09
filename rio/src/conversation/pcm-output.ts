/** Preserve Grok PCM batching independently of conversation/provider control. */
export class PcmOutput {
  private remainder = Buffer.alloc(0);
  constructor(private readonly send: (bytes: Buffer, final: boolean) => void) {}
  append(bytes: Buffer): void {
    const combined = this.remainder.length
      ? Buffer.concat([this.remainder, bytes])
      : bytes;
    let offset = 0;
    for (; offset + 960 <= combined.length; offset += 960)
      this.send(combined.subarray(offset, offset + 960), false);
    this.remainder = Buffer.from(combined.subarray(offset));
  }
  finish(): void {
    this.send(this.remainder, true);
    this.reset();
  }
  reset(): void {
    this.remainder = Buffer.alloc(0);
  }
}

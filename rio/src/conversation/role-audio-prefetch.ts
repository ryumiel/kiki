import type { RoleVoiceProvider } from "./role-voice";

type Chunk = { pcm?: Buffer; text?: string; error?: unknown };
/** Bounded private synthesis. Nothing here owns playback or scenario authority. */
export class RoleAudioPrefetch {
  private readonly controller = new AbortController();
  private readonly signal: AbortSignal;
  private text = "";
  private slow: boolean | null = null;
  private consumed = 0;
  private final = false;
  private invalid = false;
  private bytes = 0;
  private failure: unknown;
  private chain = Promise.resolve();
  private chunks: Promise<Chunk>[] = [];
  private waiters = new Set<() => void>();
  constructor(
    private readonly voice: RoleVoiceProvider,
    signal: AbortSignal,
  ) {
    this.signal = AbortSignal.any([signal, this.controller.signal]);
  }
  cancel() {
    this.controller.abort();
    this.wake();
  }
  update(text: string, slow: boolean) {
    if (this.final || this.invalid || this.signal.aborted) return;
    if (
      text.length > 1600 ||
      !text.startsWith(this.text) ||
      (this.slow !== null && slow !== this.slow)
    ) {
      this.invalid = true;
      this.cancel();
      return;
    }
    this.text = text;
    this.slow = slow;
    // Keep one final slot for any tail. Bound requests and avoid tiny prosodic fragments.
    while (this.chunks.length < 5) {
      const remaining = text.slice(this.consumed);
      let boundary = 0;
      for (let index = 11; index < remaining.length; index++) {
        if (
          (/[.!?]/.test(remaining[index]) ||
            ((index >= 35 || (this.chunks.length === 0 && index >= 17)) &&
              /[,;:]/.test(remaining[index]))) &&
          !(
            /\d/.test(remaining[index - 1] ?? "") ||
            /\d/.test(remaining[index + 1] ?? "")
          )
        ) {
          boundary = index + 1;
          break;
        }
        if (index >= 140 && /\s/.test(remaining[index])) {
          boundary = index;
          break;
        }
      }
      if (!boundary) break;
      this.enqueue(remaining.slice(0, boundary), slow);
      this.consumed += boundary;
    }
  }
  matches(text: string, slow: boolean) {
    return (
      !this.invalid &&
      !this.signal.aborted &&
      text.startsWith(this.text) &&
      (this.slow === null || slow === this.slow)
    );
  }
  finish(text: string, slow: boolean) {
    if (
      !this.matches(text, slow) ||
      this.final ||
      text.length > 1600 ||
      !text.trim()
    )
      throw new Error("ROLE_PREFIX_INVALID");
    if (this.slow !== null) this.update(text, slow);
    else {
      this.text = text;
      this.slow = slow;
    }
    this.final = true;
    const tail = text.slice(this.consumed).trim();
    if (tail) this.enqueue(tail, slow);
    if (!this.chunks.length) throw new Error("ROLE_AUDIO_EMPTY");
    this.wake();
  }
  private enqueue(text: string, slow: boolean) {
    const phrase = text.trim();
    if (!phrase) return;
    // Sequential local inference; rejection is converted immediately, never left unhandled.
    const result = this.chain.then(async (): Promise<Chunk> => {
      if (this.signal.aborted)
        return { error: new Error("ROLE_AUDIO_CANCELLED") };
      if (this.failure) return { error: this.failure };
      try {
        const pcm = await this.voice.synthesize(phrase, slow, this.signal);
        if (this.signal.aborted)
          return { error: new Error("ROLE_AUDIO_CANCELLED") };
        if (
          !Buffer.isBuffer(pcm) ||
          !pcm.length ||
          pcm.length % 2 ||
          this.bytes + pcm.length > 2_880_000
        )
          throw new Error("ROLE_AUDIO_INVALID");
        this.bytes += pcm.length;
        return { pcm, text: phrase };
      } catch (error) {
        this.failure = error;
        return { error };
      }
    });
    this.chunks.push(result);
    this.chain = result.then(() => {});
    this.wake();
  }
  private wake() {
    for (const waiter of [...this.waiters]) waiter();
  }
  private changed(): Promise<void> {
    if (this.signal.aborted)
      return Promise.reject(new Error("ROLE_AUDIO_CANCELLED"));
    return new Promise((resolve) => {
      const wake = () => {
        this.waiters.delete(wake);
        this.signal.removeEventListener("abort", wake);
        resolve();
      };
      this.waiters.add(wake);
      this.signal.addEventListener("abort", wake, { once: true });
    });
  }
  private async chunk(
    pending: Promise<Chunk>,
  ): Promise<{ pcm: Buffer; text: string }> {
    if (this.signal.aborted) throw new Error("ROLE_AUDIO_CANCELLED");
    const result = await new Promise<Chunk>((resolve, reject) => {
      const aborted = () => {
        cleanup();
        reject(new Error("ROLE_AUDIO_CANCELLED"));
      };
      const cleanup = () => this.signal.removeEventListener("abort", aborted);
      this.signal.addEventListener("abort", aborted, { once: true });
      void pending.then(
        (value) => {
          cleanup();
          resolve(value);
        },
        (error) => {
          cleanup();
          reject(error);
        },
      );
    });
    if (this.signal.aborted) throw new Error("ROLE_AUDIO_CANCELLED");
    if (result.error || !result.pcm || !result.text)
      throw result.error ?? new Error("ROLE_AUDIO_INVALID");
    return { pcm: result.pcm, text: result.text };
  }
  async firstPhrase(): Promise<{ pcm: Buffer; text: string }> {
    while (!this.chunks.length) {
      if (this.signal.aborted) throw new Error("ROLE_AUDIO_CANCELLED");
      if (this.final) throw new Error("ROLE_AUDIO_EMPTY");
      await this.changed();
    }
    return this.chunk(this.chunks[0]);
  }
  async totalSamples(): Promise<number> {
    while (!this.final) {
      if (this.signal.aborted) throw new Error("ROLE_AUDIO_CANCELLED");
      await this.changed();
    }
    let samples = 0;
    for (const pending of this.chunks)
      samples += (await this.chunk(pending)).pcm.length / 2;
    return samples;
  }
  async *phrases(): AsyncGenerator<{ pcm: Buffer; text: string }> {
    let index = 0;
    while (true) {
      if (this.signal.aborted) throw new Error("ROLE_AUDIO_CANCELLED");
      if (index < this.chunks.length)
        yield await this.chunk(this.chunks[index++]);
      else if (this.final) return;
      else await this.changed();
    }
  }
  async *audio(): AsyncGenerator<Buffer> {
    for await (const phrase of this.phrases()) yield phrase.pcm;
  }
}

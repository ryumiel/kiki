/** Response-local deadlines and metadata only; never retain audio or transcript text. */
export class ResponseWatchdog {
  private sequence = 0;
  private active: {
    sequence: number;
    generation: number;
    responseId: string | null;
    started: number;
    lastProgress: number | null;
    lastAudio: number | null;
    maxAudioGapMs: number;
    audioBytes: number;
    audioChunks: number;
    progressEvents: number;
    ignoredEvents: number;
    cancelling: boolean;
    idle: ReturnType<typeof setTimeout> | null;
    hard: ReturnType<typeof setTimeout> | null;
    periodic: ReturnType<typeof setInterval> | null;
  } | null = null;

  constructor(
    private readonly report: (record: Record<string, unknown>) => void,
    private readonly expire: () => void,
    private readonly now: () => number = () => performance.now(),
  ) {}

  start(generation: number): void {
    this.finish("superseded");
    const current = {
      sequence: ++this.sequence,
      generation,
      responseId: null as string | null,
      started: this.now(),
      lastProgress: null as number | null,
      lastAudio: null as number | null,
      maxAudioGapMs: 0,
      audioBytes: 0,
      audioChunks: 0,
      progressEvents: 0,
      ignoredEvents: 0,
      cancelling: false,
      idle: null as ReturnType<typeof setTimeout> | null,
      hard: null as ReturnType<typeof setTimeout> | null,
      periodic: null as ReturnType<typeof setInterval> | null,
    };
    this.active = current;
    current.idle = setTimeout(
      () => this.timeout(current, "first_progress_timeout"),
      30_000,
    );
    current.hard = setTimeout(
      () => this.timeout(current, "lifetime_timeout"),
      300_000,
    );
    current.periodic = setInterval(() => {
      if (this.active === current) this.snapshot("progress");
    }, 5_000);
    current.periodic.unref?.();
  }

  bind(responseId: string | undefined): boolean {
    const current = this.active;
    if (
      !current ||
      typeof responseId !== "string" ||
      responseId.length === 0 ||
      responseId.length > 256
    )
      return false;
    if (current.responseId === null) current.responseId = responseId;
    return current.responseId === responseId;
  }

  get hasRequest(): boolean {
    return this.active !== null;
  }

  accepts(responseId: string | undefined): boolean {
    const current = this.active;
    return !!current && !!responseId && current.responseId === responseId;
  }

  progress(responseId: string | undefined, audioBytes?: number): void {
    const current = this.active;
    if (!current) return;
    if (!this.accepts(responseId) || current.cancelling) {
      ++current.ignoredEvents;
      return;
    }
    const now = this.now();
    current.lastProgress = now;
    ++current.progressEvents;
    if (audioBytes !== undefined) {
      if (current.lastAudio !== null)
        current.maxAudioGapMs = Math.max(
          current.maxAudioGapMs,
          now - current.lastAudio,
        );
      current.lastAudio = now;
      current.audioBytes += audioBytes;
      ++current.audioChunks;
    }
    if (current.idle !== null) clearTimeout(current.idle);
    current.idle = setTimeout(
      () => this.timeout(current, "inactivity_timeout"),
      30_000,
    );
  }

  cancel(): void {
    const current = this.active;
    if (!current || current.cancelling) return;
    current.cancelling = true;
    if (current.idle !== null) clearTimeout(current.idle);
    current.idle = setTimeout(
      () => this.timeout(current, "cancellation_timeout"),
      30_000,
    );
  }

  finish(reason: string): void {
    const current = this.active;
    if (!current) return;
    this.snapshot(reason);
    this.active = null;
    if (current.idle !== null) clearTimeout(current.idle);
    if (current.hard !== null) clearTimeout(current.hard);
    if (current.periodic !== null) clearInterval(current.periodic);
  }

  private timeout(
    current: NonNullable<ResponseWatchdog["active"]>,
    reason: string,
  ): void {
    if (this.active !== current) return;
    this.finish(reason);
    this.expire();
  }

  private snapshot(reason: string): void {
    const current = this.active;
    if (!current) return;
    const now = this.now();
    this.report({
      reason,
      requestSequence: current.sequence,
      connectionGeneration: current.generation,
      responseId: current.responseId,
      responseAgeMs: Math.round(now - current.started),
      lastProgressAgeMs:
        current.lastProgress === null
          ? null
          : Math.round(now - current.lastProgress),
      lastAudioAgeMs:
        current.lastAudio === null ? null : Math.round(now - current.lastAudio),
      maxAudioGapMs: Math.round(current.maxAudioGapMs),
      audioBytes: current.audioBytes,
      audioDurationMs: current.audioBytes / 48,
      audioChunks: current.audioChunks,
      progressEvents: current.progressEvents,
      ignoredEvents: current.ignoredEvents,
      cancelling: current.cancelling,
    });
  }
}

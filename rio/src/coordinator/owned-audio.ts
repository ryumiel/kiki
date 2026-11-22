import type WebSocket from "ws";
import { createLogger } from "../logging";
import {
  encodeAudioEnvelope,
  encodeOwnedAudioFrame,
  parseAudioEnvelope,
} from "../transport/binary-audio";

const log = createLogger("rio:owned-audio");
type Record = {
  token: string;
  seq: number;
  offset: number;
  sealed: boolean;
  terminal: boolean;
  abortSent: boolean;
  receipt: boolean;
};

export type OwnedAudioEvent =
  | { type: "ready" | "lost"; connectionId: string }
  | {
      type: "terminal";
      connectionId: string;
      token: string;
      outcome: "drained" | "aborted";
      reason: string;
      playedSamples?: number;
    };

/** One captured socket incarnation. All callbacks and timers remain bound to it. */
export class OwnedAudioConnection {
  private id: string | null = null;
  private seq = 0;
  private nonce = 0;
  private outstanding: number | null = null;
  private setup: NodeJS.Timeout | null;
  private heartbeat: NodeJS.Timeout | null = null;
  private pongDeadline: NodeJS.Timeout | null = null;
  private sendDeadline: NodeJS.Timeout | null = null;
  private records = new Map<string, Record>();
  private bySeq = new Map<number, Record>();
  private open: Record | null = null;
  private queue: Array<Buffer | string> = [];
  private pong: string | null = null;
  private pingFrame: string | null = null;
  private sending = false;
  private closed = false;
  private interruptions = new Map<string, number>();

  constructor(
    private readonly socket: WebSocket,
    private readonly onSendError: () => void = () => {},
    private readonly onEvent: (event: OwnedAudioEvent) => void = () => {},
  ) {
    this.setup = setTimeout(() => this.fail(), 10_000);
    socket.on("message", (data, binary) => {
      if (binary) {
        this.fail();
        return;
      }
      try {
        this.receive(data.toString());
      } catch {
        this.fail();
      }
    });
    socket.on("close", () => this.close());
    socket.on("error", () => this.fail());
  }

  get connectionId(): string | null {
    return this.closed ? null : this.id;
  }

  private receive(text: string): void {
    if (this.closed) return;
    const message = parseAudioEnvelope(text);
    if (message.type === "audio_ready") {
      if (this.id) {
        this.fail();
        return;
      }
      this.id = message.connection_id;
      if (this.setup) clearTimeout(this.setup);
      this.setup = null;
      this.heartbeat = setInterval(() => this.ping(), 2_000);
      this.onEvent({ type: "ready", connectionId: this.id });
      return;
    }
    if (
      !this.id ||
      !("connection_id" in message) ||
      message.connection_id !== this.id
    )
      return;
    if (message.type === "audio_ping") {
      if (this.pong) {
        this.fail();
        return;
      }
      this.pong = encodeAudioEnvelope({
        type: "audio_pong",
        version: 1,
        connection_id: this.id,
        nonce: message.nonce,
      });
      this.pump();
    } else if (message.type === "audio_pong") {
      if (this.pongDeadline === null || message.nonce !== this.outstanding)
        return;
      this.outstanding = null;
      if (this.pongDeadline) clearTimeout(this.pongDeadline);
      this.pongDeadline = null;
    } else if (message.type === "audio_final_received") {
      const record = this.bySeq.get(message.output_seq);
      if (
        !record ||
        record.terminal ||
        record.receipt ||
        !record.sealed ||
        message.source_samples !== record.offset
      )
        return;
      record.receipt = true;
      log.info(
        {
          token: record.token,
          connectionId: this.id,
          outputSeq: record.seq,
          sourceSamples: message.source_samples,
        },
        "Audio final received by Core",
      );
    } else if (message.type === "audio_terminal") {
      const record = this.bySeq.get(message.output_seq);
      if (!record || record.terminal) return;
      if (
        message.source_samples > record.offset ||
        (message.playback_checkpoint_source_samples !== undefined &&
          message.playback_checkpoint_source_samples >
            message.source_samples) ||
        (message.outcome === "drained" &&
          (!record.sealed || message.source_samples !== record.offset))
      ) {
        this.fail();
        return;
      }
      record.terminal = true;
      this.onEvent({
        type: "terminal",
        connectionId: this.id,
        token: record.token,
        outcome: message.outcome,
        reason: message.reason,
        ...(message.playback_checkpoint_source_samples === undefined
          ? {}
          : { playedSamples: message.playback_checkpoint_source_samples }),
      });
      this.bySeq.delete(record.seq);
      this.records.delete(record.token);
      if (this.open === record) this.open = null;
      log.info(
        {
          token: record.token,
          connectionId: this.id,
          outputSeq: record.seq,
          sourceSamples: message.source_samples,
          outcome: message.outcome,
          reason: message.reason,
        },
        "Audio terminal",
      );
    }
  }

  private ping(): void {
    if (!this.id || this.outstanding !== null || this.closed) return;
    if (!Number.isSafeInteger(this.nonce + 1)) {
      this.fail();
      return;
    }
    const nonce = ++this.nonce;
    this.outstanding = nonce;
    this.pingFrame = encodeAudioEnvelope({
      type: "audio_ping",
      version: 1,
      connection_id: this.id,
      nonce,
    });
    this.pump();
  }

  begin(token: string): boolean {
    if (
      !this.id ||
      this.closed ||
      this.open ||
      this.records.has(token) ||
      !Number.isSafeInteger(this.seq + 1)
    )
      return false;
    if (this.records.size >= 1024) {
      this.fail();
      return false;
    }
    const record: Record = {
      token,
      seq: ++this.seq,
      offset: 0,
      sealed: false,
      terminal: false,
      abortSent: false,
      receipt: false,
    };
    this.records.set(token, record);
    this.bySeq.set(record.seq, record);
    this.open = record;
    this.frame(1, record.seq, 0, 24000, Buffer.alloc(0));
    log.info(
      { token, connectionId: this.id, outputSeq: record.seq },
      "Audio begin submitted",
    );
    return true;
  }
  data(token: string, bytes: Buffer): boolean {
    const record = this.records.get(token);
    if (
      !record ||
      record !== this.open ||
      record.terminal ||
      record.sealed ||
      !bytes.length ||
      bytes.length % 2 ||
      !Number.isSafeInteger(record.offset + bytes.length / 2)
    )
      return false;
    const frame = encodeOwnedAudioFrame({
      operation: 2,
      outputSeq: record.seq,
      sourceOffset: record.offset,
      sampleRate: 24000,
      payload: bytes,
    });
    record.offset += bytes.length / 2;
    this.enqueue(frame);
    return true;
  }
  final(token: string): boolean {
    const record = this.records.get(token);
    if (!record || record !== this.open || record.sealed || record.terminal)
      return false;
    const frame = encodeOwnedAudioFrame({
      operation: 3,
      outputSeq: record.seq,
      sourceOffset: record.offset,
      sampleRate: 24000,
      payload: Buffer.alloc(0),
    });
    record.sealed = true;
    this.open = null;
    this.enqueue(frame);
    log.info(
      {
        token,
        connectionId: this.id,
        outputSeq: record.seq,
        sourceSamples: record.offset,
      },
      "Audio final submitted",
    );
    return true;
  }
  abort(token: string, reason: "interrupted" | "incomplete"): void {
    const record = this.records.get(token);
    if (!record || record.terminal || record.abortSent) return;
    record.abortSent = true;
    this.frame(
      5,
      record.seq,
      0,
      0,
      Buffer.from([reason === "interrupted" ? 1 : 2]),
    );
    if (this.open === record) this.open = null;
  }
  retire(key: string): boolean {
    if (!key || this.interruptions.has(key)) return false;
    this.interruptions.set(key, this.seq);
    if (this.seq > 0) this.frame(4, this.seq, 0, 0, Buffer.alloc(0));
    return true;
  }
  private frame(
    operation: number,
    outputSeq: number,
    sourceOffset: number,
    sampleRate: number,
    payload: Buffer,
  ): void {
    this.enqueue(
      encodeOwnedAudioFrame({
        operation,
        outputSeq,
        sourceOffset,
        sampleRate,
        payload,
      }),
    );
  }
  private enqueue(frame: Buffer | string): void {
    if (!this.closed) {
      this.queue.push(frame);
      this.pump();
    }
  }
  private pump(): void {
    if (this.closed || this.sending) return;
    const frame = this.pong ?? this.pingFrame ?? this.queue.shift();
    if (!frame) return;
    if (this.pong === frame) this.pong = null;
    else if (this.pingFrame === frame) {
      this.pingFrame = null;
      this.pongDeadline = setTimeout(() => this.fail(), 5_000);
    }
    this.sending = true;
    this.sendDeadline = setTimeout(() => this.fail(), 5_000);
    try {
      this.socket.send(frame, (error) => {
        if (this.sendDeadline) clearTimeout(this.sendDeadline);
        this.sendDeadline = null;
        this.sending = false;
        if (error) {
          this.onSendError();
          this.fail();
        } else this.pump();
      });
    } catch {
      this.onSendError();
      this.fail();
    }
  }
  private fail(): void {
    if (!this.closed) {
      this.close();
      this.socket.terminate();
    }
  }
  close(): void {
    if (this.closed) return;
    this.closed = true;
    if (this.setup) clearTimeout(this.setup);
    if (this.heartbeat) clearInterval(this.heartbeat);
    if (this.pongDeadline) clearTimeout(this.pongDeadline);
    if (this.sendDeadline) clearTimeout(this.sendDeadline);
    if (this.id) this.onEvent({ type: "lost", connectionId: this.id });
    for (const record of this.records.values()) {
      if (!record.terminal)
        log.info(
          {
            token: record.token,
            connectionId: this.id,
            outputSeq: record.seq,
            sourceSamples: record.offset,
            outcome: "aborted",
            reason: "transport_lost",
          },
          "Audio terminal",
        );
    }
    this.records.clear();
    this.bySeq.clear();
    this.queue = [];
    this.pong = null;
    this.pingFrame = null;
    this.open = null;
  }
}

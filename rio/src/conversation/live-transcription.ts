import type { ClientRequest } from "node:http";
import * as https from "node:https";
import WebSocket from "ws";
import { createLogger } from "../logging";
import type { OpenAITransportFixture } from "./openai";
import { readAccessToken } from "./openai-credentials";
import type { NativeTurnIdentity } from "./provider";

export interface LiveTranscript {
  text: string;
  unclear: boolean;
}
export interface LiveTranscription {
  connect(): Promise<void>;
  onHealth?(callback: (ready: boolean) => void): void;
  begin(turn: NativeTurnIdentity, onPartial: (text: string) => void): void;
  append(pcm: Buffer): void;
  commit(signal: AbortSignal): Promise<LiveTranscript>;
  discard(): Promise<void>;
  disconnect(): Promise<void>;
}

const log = createLogger("rio:live-transcription");

const LIMIT = 65_536;
const TEXT_LIMIT = 8_000;
const INPUT_LIMIT = 24_000 * 2 * 60;
const SETUP_MS = 10_000;
const FINAL_MS = 10_000;
const CLEAR_MS = 2_000;
type TranscriptionDelay = "low" | "minimal";
const requestedDelay = (): TranscriptionDelay => {
  const value = process.env.RIO_TRAINING_TRANSCRIPTION_DELAY;
  if (value === undefined) return "low";
  if (value === "low" || value === "minimal") return value;
  throw new Error("INVALID_TRAINING_TRANSCRIPTION_DELAY");
};
const session = (delay: TranscriptionDelay) => ({
  type: "transcription",
  audio: {
    input: {
      format: { type: "audio/pcm", rate: 24_000 },
      transcription: {
        model: "gpt-live-transcribe",
        prompt: "A training-only naval aviation radio conversation at Fallon.",
        keywords: ["Navy Fallon Tower", "Gunfighter"],
        languages: ["en"],
        delay,
      },
      turn_detection: null,
    },
  },
});
const failure = () => new Error("LIVE_TRANSCRIPTION_FAILED");
const record = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);
type TurnOutcome = "success" | "cancelled" | "failure" | "silence";
interface TurnTiming {
  began: number;
  firstAppend: number | null;
  lastAppend: number | null;
  firstSend: number | null;
  lastSend: number | null;
  firstPartial: number | null;
  lastPartial: number | null;
  commitSend: number | null;
  commitAck: number | null;
  finalReceived: number | null;
  appendCount: number;
  sendCount: number;
  partialCount: number;
  firstSendCallback: number | null;
  lastSendCallback: number | null;
  sendCallbackCount: number;
  maxSendCallbackDelayMs: number;
}
interface Turn {
  timing: TurnTiming;
  identity: NativeTurnIdentity;
  partial: (text: string) => void;
  text: string;
  bytes: number;
  audible: boolean;
  item?: string;
  acknowledged: boolean;
  final?: LiveTranscript;
  resolve?: (value: LiveTranscript) => void;
  reject?: (reason: Error) => void;
  timer?: ReturnType<typeof setTimeout>;
  removeAbort?: () => void;
}
interface Connection {
  alive: boolean;
  ready: boolean;
  socket?: WebSocket;
  request?: ClientRequest;
  timer?: ReturnType<typeof setTimeout>;
  resolve?: () => void;
  reject?: (reason: Error) => void;
  clearResolve?: () => void;
  clearReject?: (reason: Error) => void;
  retired: Set<string>;
}

/** Dedicated transcription only: never generates responses or grants dialogue authority. */
export class OpenAILiveTranscription implements LiveTranscription {
  private connection?: Connection;
  private connecting?: Promise<void>;
  private turn?: Turn;
  private discarding?: Promise<void>;
  private lifecycle = 0;
  private health?: (ready: boolean) => void;
  private readonly requestedTranscriptionDelay = requestedDelay();
  constructor(
    private readonly authPath: string,
    private readonly fixture: OpenAITransportFixture = {},
  ) {}

  onHealth(callback: (ready: boolean) => void): void {
    this.health = callback;
  }

  private notifyHealth(ready: boolean): void {
    try {
      this.health?.(ready);
    } catch {
      /* Observers cannot interrupt transport cleanup. */
    }
  }

  connect(): Promise<void> {
    if (this.discarding) {
      const lifecycle = this.lifecycle;
      return this.discarding.then(() => {
        if (lifecycle !== this.lifecycle) throw failure();
        return this.open();
      });
    }
    return this.open();
  }

  private open(): Promise<void> {
    if (this.connection?.ready) return Promise.resolve();
    if (this.connecting) return this.connecting;
    const conn: Connection = { alive: true, ready: false, retired: new Set() };
    this.connection = conn;
    const attempt = new Promise<void>((resolve, reject) => {
      conn.resolve = resolve;
      conn.reject = reject;
      conn.timer = setTimeout(() => this.fail(conn), SETUP_MS);
      void (async () => {
        try {
          const access = await readAccessToken(this.authPath);
          if (!this.current(conn)) throw failure();
          const minted = await this.mint(conn, access);
          if (!this.current(conn)) throw failure();
          const token = record(minted.client_secret)
            ? minted.client_secret
            : minted;
          if (
            typeof token.value !== "string" ||
            !/^[A-Za-z0-9._~+/-]+=*$/.test(token.value) ||
            token.value.length > 8192 ||
            typeof token.expires_at !== "number" ||
            !Number.isFinite(token.expires_at) ||
            token.expires_at > 100_000_000_000 ||
            token.expires_at - Date.now() / 1000 < 10
          )
            throw failure();
          const socket = (
            this.fixture.websocket ?? ((u, p, o) => new WebSocket(u, p, o))
          )(
            "wss://api.openai.com/v1/realtime?intent=transcription",
            ["realtime", `openai-insecure-api-key.${token.value}`],
            {
              maxPayload: LIMIT,
              handshakeTimeout: SETUP_MS,
              followRedirects: false,
              perMessageDeflate: false,
            },
          );
          conn.socket = socket;
          socket.on("error", () => this.fail(conn));
          socket.on("close", () => this.fail(conn));
          socket.on("open", () => {
            if (this.current(conn))
              this.send(conn, {
                type: "session.update",
                session: session(this.requestedTranscriptionDelay),
              });
          });
          socket.on("message", (raw) => {
            if (!this.current(conn)) return;
            try {
              if (Buffer.byteLength(raw.toString()) > LIMIT) throw failure();
              const event: unknown = JSON.parse(raw.toString());
              if (!record(event)) throw failure();
              this.receive(conn, event);
            } catch {
              this.fail(conn);
            }
          });
        } catch {
          this.fail(conn);
        }
      })();
    });
    this.connecting = attempt;
    void attempt
      .finally(() => {
        if (this.connecting === attempt) this.connecting = undefined;
      })
      .catch(() => {});
    return attempt;
  }

  begin(identity: NativeTurnIdentity, partial: (text: string) => void): void {
    if (!this.connection?.ready || this.turn || this.discarding)
      throw failure();
    this.turn = {
      identity: { ...identity },
      timing: {
        began: performance.now(),
        firstAppend: null,
        lastAppend: null,
        firstSend: null,
        lastSend: null,
        firstPartial: null,
        lastPartial: null,
        commitSend: null,
        commitAck: null,
        finalReceived: null,
        appendCount: 0,
        sendCount: 0,
        partialCount: 0,
        firstSendCallback: null,
        lastSendCallback: null,
        sendCallbackCount: 0,
        maxSendCallbackDelayMs: 0,
      },
      partial,
      text: "",
      bytes: 0,
      audible: false,
      acknowledged: false,
    };
  }

  append(pcm: Buffer): void {
    const turn = this.turn;
    const conn = this.connection;
    if (!turn || !conn?.ready || turn.resolve || this.discarding)
      throw failure();
    if (
      !Buffer.isBuffer(pcm) ||
      pcm.length % 2 ||
      turn.bytes + pcm.length > INPUT_LIMIT
    ) {
      this.fail(conn);
      throw failure();
    }
    const appended = performance.now();
    turn.timing.firstAppend ??= appended;
    turn.timing.lastAppend = appended;
    turn.timing.appendCount++;
    turn.bytes += pcm.length;
    for (let offset = 0; offset < pcm.length; offset += 2) {
      if (Math.abs(pcm.readInt16LE(offset)) > 32) turn.audible = true;
    }
    for (let offset = 0; offset < pcm.length; offset += 24_000) {
      const sent = performance.now();
      turn.timing.firstSend ??= sent;
      turn.timing.lastSend = sent;
      turn.timing.sendCount++;
      this.send(conn, {
        type: "input_audio_buffer.append",
        audio: pcm.subarray(offset, offset + 24_000).toString("base64"),
      });
    }
  }

  async commit(signal: AbortSignal): Promise<LiveTranscript> {
    const turn = this.turn;
    const conn = this.connection;
    if (!turn || !conn?.ready || turn.resolve || this.discarding)
      throw failure();
    if (signal.aborted) {
      await this.discard();
      throw failure();
    }
    if (!turn.audible || turn.bytes < 4_800) {
      this.settleTurn(undefined, "silence");
      await this.discard();
      if (signal.aborted) throw failure();
      return { text: "", unclear: true };
    }
    return new Promise<LiveTranscript>((resolve, reject) => {
      turn.resolve = resolve;
      turn.reject = reject;
      turn.timer = setTimeout(() => this.fail(conn), FINAL_MS);
      const abort = () => {
        void this.discard().catch(() => {});
      };
      signal.addEventListener("abort", abort, { once: true });
      turn.removeAbort = () => signal.removeEventListener("abort", abort);
      turn.timing.commitSend = performance.now();
      this.send(conn, { type: "input_audio_buffer.commit" });
    });
  }

  discard(): Promise<void> {
    if (this.discarding) return this.discarding;
    const conn = this.connection;
    this.settleTurn(undefined, "cancelled");
    if (!conn) return Promise.resolve();
    const lifecycle = this.lifecycle;
    const operation = (async () => {
      try {
        if (conn.ready) {
          await new Promise<void>((resolve, reject) => {
            conn.clearResolve = resolve;
            conn.clearReject = reject;
            conn.timer = setTimeout(() => this.fail(conn), CLEAR_MS);
            this.send(conn, { type: "input_audio_buffer.clear" });
          });
        }
      } finally {
        // Unknown item IDs may arrive after clear. A fresh connection is the
        // fence that prevents a canceled capture from becoming a successor.
        this.fail(conn, true);
      }
      if (lifecycle !== this.lifecycle) throw failure();
      await this.open();
      if (lifecycle !== this.lifecycle || !this.connection?.ready)
        throw failure();
    })();
    this.discarding = operation;
    void operation
      .finally(() => {
        if (this.discarding === operation) this.discarding = undefined;
      })
      .catch(() => {});
    return operation;
  }

  async disconnect(): Promise<void> {
    this.lifecycle++;
    const conn = this.connection;
    this.settleTurn(undefined, "cancelled");
    if (conn) this.fail(conn, true);
    await this.discarding?.catch(() => {});
  }

  private current(conn: Connection): boolean {
    return conn.alive && this.connection === conn;
  }
  private send(conn: Connection, event: object): void {
    try {
      if (
        !this.current(conn) ||
        conn.socket?.readyState !== WebSocket.OPEN ||
        conn.socket.bufferedAmount > INPUT_LIMIT
      )
        throw failure();
      const sent = performance.now();
      const type = (event as { type?: string }).type;
      const turn = type === "input_audio_buffer.append" ? this.turn : undefined;
      conn.socket.send(JSON.stringify(event), (error) => {
        if (turn && this.turn === turn && this.current(conn)) {
          const callbackAt = performance.now();
          turn.timing.firstSendCallback ??= callbackAt;
          turn.timing.lastSendCallback = callbackAt;
          turn.timing.sendCallbackCount++;
          turn.timing.maxSendCallbackDelayMs = Math.max(
            turn.timing.maxSendCallbackDelayMs,
            callbackAt - sent,
          );
        }
        if (error) this.fail(conn);
      });
    } catch {
      this.fail(conn);
    }
  }
  private receive(conn: Connection, event: Record<string, unknown>): void {
    if (typeof event.type !== "string" || event.type === "error")
      throw failure();
    if (event.type === "session.updated") {
      const effective = record(event.session) ? event.session : {};
      const audio = record(effective.audio) ? effective.audio : {};
      const input = record(audio.input) ? audio.input : {};
      const format = record(input.format) ? input.format : {};
      const transcription = record(input.transcription)
        ? input.transcription
        : {};
      if (
        conn.ready ||
        effective.type !== "transcription" ||
        format.type !== "audio/pcm" ||
        format.rate !== 24_000 ||
        transcription.model !== "gpt-live-transcribe" ||
        JSON.stringify(transcription.languages) !== '["en"]' ||
        input.turn_detection !== null
      )
        throw failure();
      conn.ready = true;
      clearTimeout(conn.timer);
      conn.resolve?.();
      conn.resolve = undefined;
      conn.reject = undefined;
      this.notifyHealth(true);
      return;
    }
    if (event.type === "input_audio_buffer.cleared") {
      if (conn.clearResolve) {
        clearTimeout(conn.timer);
        conn.clearResolve();
        conn.clearResolve = undefined;
        conn.clearReject = undefined;
      }
      return;
    }
    const relevant =
      event.type === "input_audio_buffer.committed" ||
      event.type === "conversation.item.input_audio_transcription.delta" ||
      event.type === "conversation.item.input_audio_transcription.completed" ||
      event.type === "conversation.item.input_audio_transcription.failed";
    if (!relevant) return;
    const turn = this.turn;
    if (!turn || this.discarding) return;
    if (
      typeof event.item_id !== "string" ||
      !event.item_id ||
      event.item_id.length > 256
    )
      throw failure();
    if (conn.retired.has(event.item_id)) return;
    if (turn.item && turn.item !== event.item_id) throw failure();
    turn.item = event.item_id;
    if (event.type === "input_audio_buffer.committed") {
      if (!turn.resolve || turn.acknowledged) throw failure();
      turn.acknowledged = true;
      turn.timing.commitAck = performance.now();
    } else if (event.type.endsWith(".failed")) throw failure();
    else if (event.type.endsWith(".delta")) {
      if (
        typeof event.delta !== "string" ||
        turn.text.length + event.delta.length > TEXT_LIMIT
      )
        throw failure();
      turn.text += event.delta;
      const received = performance.now();
      turn.timing.firstPartial ??= received;
      turn.timing.lastPartial = received;
      turn.timing.partialCount++;
      if (turn.audible) turn.partial(turn.text);
    } else {
      if (
        !turn.resolve ||
        typeof event.transcript !== "string" ||
        event.transcript.length > TEXT_LIMIT ||
        turn.final
      )
        throw failure();
      turn.timing.finalReceived = performance.now();
      const text = event.transcript.trim();
      turn.final = {
        text: turn.audible ? text : "",
        unclear: !turn.audible || !text,
      };
    }
    if (turn.final && turn.acknowledged && turn.resolve) {
      conn.retired.add(event.item_id);
      const final = turn.final;
      this.settleTurn(final);
      // Keep the remembered item IDs bounded without ever reusing unsafe history.
      if (conn.retired.size >= 128) this.fail(conn);
    }
  }
  private settleTurn(
    value?: LiveTranscript,
    outcome: TurnOutcome = value ? "success" : "failure",
  ): void {
    const turn = this.turn;
    this.turn = undefined;
    if (!turn) return;
    clearTimeout(turn.timer);
    turn.removeAbort?.();
    const settled = performance.now();
    const timing = turn.timing;
    const elapsed = (at: number | null) =>
      at === null ? null : Math.max(0, at - timing.began);
    try {
      log.debug(
        {
          ...turn.identity,
          outcome,
          requestedTranscriptionDelay: this.requestedTranscriptionDelay,
          beganMonotonicMs: timing.began,
          settledMonotonicMs: settled,
          durationMs: elapsed(settled),
          audioDurationMs: turn.bytes / 48,
          appendCount: timing.appendCount,
          sendCount: timing.sendCount,
          partialCount: timing.partialCount,
          sendCallbackCount: timing.sendCallbackCount,
          firstSendCallbackMs: elapsed(timing.firstSendCallback),
          lastSendCallbackMs: elapsed(timing.lastSendCallback),
          maxSendCallbackDelayMs: timing.maxSendCallbackDelayMs,
          firstAppendMs: elapsed(timing.firstAppend),
          lastAppendMs: elapsed(timing.lastAppend),
          firstSendEnqueueMs: elapsed(timing.firstSend),
          lastSendEnqueueMs: elapsed(timing.lastSend),
          firstPartialReceivedMs: elapsed(timing.firstPartial),
          lastPartialReceivedMs: elapsed(timing.lastPartial),
          commitSendEnqueueMs: elapsed(timing.commitSend),
          commitAckReceivedMs: elapsed(timing.commitAck),
          finalReceivedMs: elapsed(timing.finalReceived),
          settledMs: elapsed(settled),
        },
        "Live transcription turn timing",
      );
    } catch {
      /* Telemetry cannot interrupt settling or cancellation. */
    }
    if (value) turn.resolve?.(value);
    else turn.reject?.(failure());
  }
  private fail(conn: Connection, intentional = false): void {
    if (!conn.alive) return;
    const lostReady = conn.ready && this.connection === conn;
    conn.alive = false;
    conn.ready = false;
    clearTimeout(conn.timer);
    conn.request?.destroy();
    conn.socket?.terminate();
    conn.reject?.(failure());
    conn.clearReject?.(failure());
    conn.resolve = undefined;
    conn.reject = undefined;
    conn.clearResolve = undefined;
    conn.clearReject = undefined;
    if (this.connection === conn) {
      this.connection = undefined;
      this.settleTurn(undefined);
    }
    if (lostReady && !intentional) this.notifyHealth(false);
  }
  private mint(
    conn: Connection,
    access: string,
  ): Promise<Record<string, unknown>> {
    return new Promise((resolve, reject) => {
      const body = JSON.stringify({
        session: session(this.requestedTranscriptionDelay),
      });
      const request = (this.fixture.request ?? https.request)(
        "https://api.openai.com/v1/realtime/client_secrets",
        {
          method: "POST",
          headers: {
            Authorization: `Bearer ${access}`,
            "Content-Type": "application/json",
            "Content-Length": Buffer.byteLength(body),
          },
        },
        (response) => {
          if (
            !this.current(conn) ||
            response.statusCode !== 200 ||
            response.headers.location
          ) {
            response.destroy();
            reject(failure());
            return;
          }
          const chunks: Buffer[] = [];
          let size = 0;
          response.on("data", (part: Buffer) => {
            size += part.length;
            if (size > LIMIT) {
              response.destroy();
              reject(failure());
            } else chunks.push(part);
          });
          response.on("error", () => reject(failure()));
          response.on("aborted", () => reject(failure()));
          response.on("end", () => {
            conn.request = undefined;
            try {
              const data: unknown = JSON.parse(
                Buffer.concat(chunks).toString("utf8"),
              );
              if (!record(data)) throw failure();
              resolve(data);
            } catch {
              reject(failure());
            }
          });
        },
      );
      conn.request = request;
      request.on("error", () => reject(failure()));
      request.end(body);
    });
  }
}

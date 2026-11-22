import { randomUUID } from "node:crypto";
import type { ClientRequest, IncomingMessage, RequestOptions } from "node:http";
import https from "node:https";
import WebSocket from "ws";
import { createLogger } from "../logging";
import { readAccessToken } from "./openai-credentials";
import {
  type AudioIdentity,
  createRetirement,
  progressRetirement,
  RETIREMENT_ACK_MS,
  type RetirementEffect,
  type RetirementState,
  retiring,
} from "./openai-retirement";
import { pcmSamplesToMs } from "./playback-retirement";
import type {
  ConversationProvider,
  NativeAudioEvent,
  NativeConversationProvider,
  NativeToolProposal,
  NativeTranscriptEvent,
  NativeTurnIdentity,
  ProviderContext,
  ProviderResponseDirective,
  ProviderSessionConfig,
  ProviderToolProposal,
  ProviderToolResult,
} from "./provider";
import { isReadOnlyTool } from "./read-only-tools";

const textTimingLog = createLogger("rio:openai");

const MINT_URL = "https://api.openai.com/v1/realtime/client_secrets";
const MODEL = "gpt-realtime-2.1";
const SETUP_MS = 9_000;
const ACK_MS = RETIREMENT_ACK_MS;
const MAX_WIRE = 65_536;
const MAX_BUFFER = 2 * 1024 * 1024;
const MAX_SAMPLES = 1_440_000;
const FRAME_SAMPLES = 480;
const MAX_TOOL_CALLS = 64;
const INTEGRATION_TRANSCRIPTION = "gpt-4o-mini-transcribe";
const failure = () => new Error("OPENAI_SETUP_FAILED");
const safeId = (value: unknown): value is string =>
  typeof value === "string" && value.length > 0 && value.length <= 128;
const secret = (value: unknown): value is string =>
  typeof value === "string" &&
  value.length > 0 &&
  value.length <= 8192 &&
  /^[!#$%&'*+.^_`|~0-9A-Za-z-]+$/.test(value);
const record = (value: unknown): value is Record<string, unknown> =>
  !!value && typeof value === "object" && !Array.isArray(value);
const fixedConfig = (config: ProviderSessionConfig, integration = false) => ({
  type: "realtime",
  model: MODEL,
  instructions: config.instructions,
  tools: config.tools,
  ...(config.reasoningEffort
    ? { reasoning: { effort: config.reasoningEffort } }
    : {}),
  ...(config.textOnly ? { output_modalities: ["text"] } : {}),
  audio: {
    input: {
      format: { type: "audio/pcm", rate: 24000 },
      transcription: integration ? { model: INTEGRATION_TRANSCRIPTION } : null,
      turn_detection: null,
    },
    output: { format: { type: "audio/pcm", rate: 24000 }, voice: "marin" },
  },
});
function effectiveMatches(
  actual: unknown,
  expected: ReturnType<typeof fixedConfig>,
): boolean {
  if (
    !record(actual) ||
    actual.type !== expected.type ||
    actual.model !== expected.model ||
    actual.instructions !== expected.instructions ||
    !Array.isArray(actual.tools) ||
    JSON.stringify(actual.tools) !== JSON.stringify(expected.tools)
  )
    return false;
  if (
    expected.reasoning &&
    (!record(actual.reasoning) ||
      actual.reasoning.effort !== expected.reasoning.effort)
  )
    return false;
  const audio = actual.audio;
  if (!record(audio) || !record(audio.input) || !record(audio.output))
    return false;
  const input = audio.input,
    output = audio.output;
  const inputFormat = input.format,
    outputFormat = output.format;
  return (
    record(inputFormat) &&
    record(outputFormat) &&
    inputFormat.type === "audio/pcm" &&
    inputFormat.rate === 24000 &&
    outputFormat.type === "audio/pcm" &&
    outputFormat.rate === 24000 &&
    input.turn_detection === null &&
    (!expected.audio.input.transcription ||
      (record(input.transcription) &&
        input.transcription.model ===
          expected.audio.input.transcription.model)) &&
    output.voice === "marin"
  );
}
type Message = Record<string, unknown>;
function terminalAudio(output: unknown, completed = false): AudioIdentity[] {
  if (!Array.isArray(output)) throw failure();
  const audio: AudioIdentity[] = [];
  for (const item of output) {
    if (
      !record(item) ||
      !safeId(item.id) ||
      (completed && item.status !== "completed")
    )
      throw failure();
    if (item.type === "function_call") {
      if (
        !safeId(item.call_id) ||
        !safeId(item.name) ||
        typeof item.arguments !== "string" ||
        item.arguments.length > MAX_WIRE
      )
        throw failure();
      continue;
    }
    if (
      item.type !== "message" ||
      item.role !== "assistant" ||
      !Array.isArray(item.content)
    )
      throw failure();
    for (
      let contentIndex = 0;
      contentIndex < item.content.length;
      contentIndex++
    ) {
      const content = item.content[contentIndex];
      if (
        !record(content) ||
        (content.type !== "output_audio" && content.type !== "output_text") ||
        (content.type === "output_text" && typeof content.text !== "string") ||
        (content.type === "output_audio" &&
          typeof content.transcript !== "string")
      )
        throw failure();
      if (content.type === "output_audio")
        audio.push({ itemId: item.id, contentIndex });
    }
  }
  return audio;
}
type Pending = {
  resolve: () => void;
  reject: () => void;
  timer: ReturnType<typeof setTimeout>;
};
type Output = {
  responseId: string;
  itemId: string;
  contentIndex: number;
  samples: number;
  delivered: number;
  queue: Buffer[];
  queuedBytes: number;
  finalReceived: boolean;
  finalEmitted: boolean;
  generationDone: boolean;
  generationEmitted: boolean;
  timer: ReturnType<typeof setTimeout> | null;
  deadline: number | null;
  pacingRetired: boolean;
  dispatching: boolean;
};
type Connection = {
  alive: boolean;
  ready: boolean;
  bound: string | null;
  socket: WebSocket | null;
  request: ClientRequest | null;
  setupReject: ((error: Error) => void) | null;
  deadline: ReturnType<typeof setTimeout> | null;
  pending: Map<string, Pending>;
  output: Output | null;
  responseId: string | null;
  responseRequested?: boolean;
  integrationAssistantItem?: string;
  integrationItemChanged?: boolean;
  committedInput?: string;
  transcriptText: string;
  retirement: RetirementState;
  retirementTimer: ReturnType<typeof setTimeout> | null;
  pendingTools: number;
  toolOutputs: Array<{ callId: string; output: string; transient?: boolean }>;
  queryItems: Set<string>;
  toolOutputBytes: number;
  continuationEarned: boolean;
  continuationSent: boolean;
  generationAccepted: boolean;
  retiredResponseId: string | null;
  staged: number;
  awaitingClear: boolean;
  calls: Set<string>;
  context: ProviderContext;
  contextUpdates: Array<ReturnType<typeof fixedConfig>>;
};
export interface OpenAITransportFixture {
  /** Test factory receives the immutable production origin and request options. */
  request?: (
    url: string,
    options: RequestOptions,
    callback: (response: IncomingMessage) => void,
  ) => ClientRequest;
  websocket?: (
    url: string,
    protocols: string[],
    options: WebSocket.ClientOptions,
  ) => WebSocket;
}

/** Direct provider transport. Session, not this adapter, grants tool and media authority. */
export class OpenAIProvider
  implements ConversationProvider, NativeConversationProvider
{
  readonly id = "openai";
  readonly native: NativeConversationProvider = this;
  readonly capabilities = {
    media: "native",
    text: true,
    tools: true,
    reconnect: "manual",
    interruption: "cancel-response",
  } as const;
  private config: ProviderSessionConfig | null = null;
  private textRequest: {
    connection: Connection;
    tool?: string;
    response: string | null;
    isolated: boolean;
    arguments: string;
    argumentItem: string | null;
    onArguments?: (text: string) => void;
    resolve: (text: string) => void;
    reject: (error: Error) => void;
    cleanup: () => void;
    timing: {
      requestId: string;
      started: number;
      enqueue: number | null;
      created: number | null;
      firstArguments: number | null;
      inputBytes: number;
      instructionsBytes: number;
      toolsBytes: number;
      correlation: Record<string, string | number>;
      outcome: "failure" | "cancelled" | "timeout";
    };
  } | null = null;
  /** Bounded text request; isolated input keeps speculative results out of history. */
  requestText(
    text: string,
    signal: AbortSignal,
    tool?: string,
    options?: { isolated?: boolean; onArguments?: (text: string) => void },
  ): Promise<string> {
    const conn = this.active;
    if (
      !conn?.ready ||
      !this.config?.textOnly ||
      this.textRequest ||
      signal.aborted ||
      text.length > 16000
    )
      return Promise.reject(failure());
    return new Promise((resolve, reject) => {
      const timing = {
        requestId: randomUUID(),
        started: performance.now(),
        enqueue: null as number | null,
        created: null as number | null,
        firstArguments: null as number | null,
        inputBytes: Buffer.byteLength(text),
        instructionsBytes: Buffer.byteLength(this.config!.instructions),
        toolsBytes: Buffer.byteLength(JSON.stringify(this.config!.tools)),
        correlation: {} as Record<string, string | number>,
        outcome: "failure" as "failure" | "cancelled" | "timeout",
      };
      // Only explicitly allowlisted identity fields are observable. Input and
      // configuration contents, output arguments and credentials stay private.
      try {
        const context: unknown = JSON.parse(text);
        if (record(context)) {
          if (
            ["speculative", "released", "startup", "turn", "decision"].includes(
              String(context.phase),
            )
          )
            timing.correlation.phase = String(context.phase);
          if (record(context.turn)) {
            if (safeId(context.turn.operationId))
              timing.correlation.operationId = context.turn.operationId;
            for (const key of ["utteranceId", "authorityEpoch"])
              if (
                typeof context.turn[key] === "number" &&
                Number.isSafeInteger(context.turn[key])
              )
                timing.correlation[key] = context.turn[key] as number;
          }
        }
      } catch {
        /* Non-JSON text requests remain supported. */
      }
      const abort = () => {
        timing.outcome = "cancelled";
        this.fail(conn);
      };
      const timer = setTimeout(() => {
        timing.outcome = "timeout";
        this.fail(conn);
      }, 30000);
      this.textRequest = {
        connection: conn,
        tool,
        response: null,
        isolated: options?.isolated === true,
        arguments: "",
        argumentItem: null,
        onArguments: options?.onArguments,
        timing,
        resolve,
        reject,
        cleanup: () => {
          clearTimeout(timer);
          signal.removeEventListener("abort", abort);
        },
      };
      signal.addEventListener("abort", abort, { once: true });
      try {
        const input = {
          type: "message",
          role: "user",
          content: [{ type: "input_text", text }],
        };
        if (!options?.isolated)
          this.send(conn, { type: "conversation.item.create", item: input });
        timing.enqueue = performance.now();
        this.send(conn, {
          type: "response.create",
          response: {
            output_modalities: ["text"],
            ...(options?.isolated
              ? { conversation: "none", input: [input] }
              : {}),
            max_output_tokens: 1800,
            ...(tool ? { tool_choice: { type: "function", name: tool } } : {}),
          },
        });
      } catch {
        this.fail(conn);
      }
    });
  }

  private active: Connection | null = null;
  private connecting: Promise<void> | null = null;
  private state = "idle";
  private health: (connected: boolean) => void = () => {};
  private responseDone: () => void = () => {};
  private nativeTool: (
    proposal: NativeToolProposal,
  ) => Promise<ProviderToolResult | null> = async () => null;
  private nativeAudio: (event: NativeAudioEvent) => boolean = () => false;
  private nativeResponse: (operationId: string, responseId: string) => boolean =
    () => false;
  private nativeGenerationDone: (
    operationId: string,
    responseId: string,
    output?: { itemId: string; contentIndex: number; finalSamples: number },
  ) => boolean = () => false;
  private nativeOutputDone: (
    operationId: string,
    responseId: string,
    finalSamples: number,
  ) => boolean = () => false;
  private nativeTranscript: (event: NativeTranscriptEvent) => boolean = () =>
    false;
  constructor(
    private readonly authPath: string,
    private readonly fixture: OpenAITransportFixture = {},
    private readonly route: "native" | "integration" = "native",
  ) {}

  configure(config: ProviderSessionConfig): void {
    if (this.active) throw new Error("OPENAI_ALREADY_ACTIVE");
    if (
      config.profile?.model !== MODEL ||
      config.profile.voice !== "marin" ||
      config.profile.language !== "en" ||
      config.profile.turnMode !== "ptt"
    )
      throw failure();
    if (
      config.reasoningEffort !== undefined &&
      config.reasoningEffort !== "minimal" &&
      config.reasoningEffort !== "low"
    )
      throw failure();
    this.config = config;
  }
  connect(): Promise<void> {
    if (this.connecting) return this.connecting;
    if (this.state === "connected") return Promise.resolve();
    if (!this.config) return Promise.reject(failure());
    const conn: Connection = {
      alive: true,
      ready: false,
      bound: null,
      socket: null,
      request: null,
      setupReject: null,
      deadline: null,
      pending: new Map(),
      output: null,
      responseId: null,
      transcriptText: "",
      retirement: createRetirement(randomUUID()),
      retirementTimer: null,
      pendingTools: 0,
      toolOutputs: [],
      toolOutputBytes: 0,
      continuationEarned: false,
      continuationSent: false,
      generationAccepted: false,
      retiredResponseId: null,
      staged: 0,
      awaitingClear: false,
      calls: new Set(),
      context: { channel: null },
      contextUpdates: [],
      queryItems: new Set(),
    };
    this.active = conn;
    this.state = "connecting";
    const started = Date.now();
    const attempt = new Promise<void>((resolve, reject) => {
      conn.setupReject = reject;
      conn.deadline = setTimeout(() => this.fail(conn), SETUP_MS);
      void (async () => {
        try {
          const access = await readAccessToken(this.authPath);
          this.assertAlive(conn);
          const minted = await this.mint(conn, access);
          this.assertAlive(conn);
          const candidate = record(minted.client_secret)
            ? minted.client_secret
            : minted;
          if (
            !secret(candidate.value) ||
            typeof candidate.expires_at !== "number" ||
            !Number.isFinite(candidate.expires_at) ||
            candidate.expires_at > 100_000_000_000 ||
            candidate.expires_at - Date.now() / 1000 < 10
          )
            throw failure();
          const token = candidate.value;
          this.assertAlive(conn);
          if (candidate.expires_at - Date.now() / 1000 < 10) throw failure();
          const url = `wss://api.openai.com/v1/realtime?model=${MODEL}`;
          const protocols = ["realtime", `openai-insecure-api-key.${token}`];
          const options: WebSocket.ClientOptions = {
            maxPayload: MAX_WIRE,
            handshakeTimeout: Math.max(1, SETUP_MS - (Date.now() - started)),
            followRedirects: false,
            perMessageDeflate: false,
          };
          const socket = (
            this.fixture.websocket ?? ((u, p, o) => new WebSocket(u, p, o))
          )(url, protocols, options);
          if (!conn.alive) {
            socket.terminate();
            return;
          }
          conn.socket = socket;
          socket.on("open", () => {
            if (!conn.alive) return;
            try {
              this.send(conn, {
                type: "session.update",
                session: fixedConfig(
                  this.config!,
                  this.route === "integration",
                ),
              });
            } catch {
              this.fail(conn);
            }
          });
          socket.on("message", (raw) => this.receive(conn, raw));
          socket.on("error", () => this.fail(conn));
          socket.on("close", () => this.fail(conn));
          conn.pending.set("setup", {
            resolve: () => {
              if (!conn.alive) return;
              conn.ready = true;
              this.state = "connected";
              if (conn.deadline) clearTimeout(conn.deadline);
              conn.deadline = null;
              conn.setupReject = null;
              resolve();
              this.health(true);
            },
            reject: () => reject(failure()),
            timer: conn.deadline!,
          });
        } catch (error) {
          this.fail(
            conn,
            this.route === "integration" &&
              error instanceof Error &&
              error.message === "OPENAI_SOURCE_UNSAFE"
              ? new Error(
                  "OpenAI credential unavailable. Set RIO_CODEX_AUTH_PATH to the private Codex credential owned by the Rio account and restart Rio.",
                )
              : undefined,
          );
        }
      })();
    });
    this.connecting = attempt;
    void attempt
      .finally(() => {
        if (this.connecting === attempt) this.connecting = null;
      })
      .catch(() => {});
    return attempt;
  }
  private assertAlive(conn: Connection): void {
    if (!conn.alive || this.active !== conn) throw failure();
  }
  private mint(conn: Connection, access: string): Promise<Message> {
    return new Promise((resolve, reject) => {
      const body = JSON.stringify({
        session: { type: "realtime", model: MODEL },
      });
      const request = (this.fixture.request ?? https.request)(
        MINT_URL,
        {
          method: "POST",
          headers: {
            Authorization: `Bearer ${access}`,
            "Content-Type": "application/json",
            "Content-Length": Buffer.byteLength(body),
          },
        },
        (response) => {
          if (response.statusCode !== 200 || response.headers.location) {
            response.destroy();
            reject(failure());
            return;
          }
          let size = 0;
          const chunks: Buffer[] = [];
          response.on("data", (part: Buffer) => {
            size += part.length;
            if (size > MAX_WIRE) {
              response.destroy();
              reject(failure());
              return;
            }
            chunks.push(part);
          });
          response.on("end", () => {
            if (conn.request === request) conn.request = null;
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
          response.on("error", () => {
            if (conn.request === request) conn.request = null;
            reject(failure());
          });
        },
      );
      conn.request = request;
      request.on("error", () => {
        if (conn.request === request) conn.request = null;
        reject(failure());
      });
      if (!conn.alive) {
        request.destroy();
        reject(failure());
        return;
      }
      request.end(body);
    });
  }
  private send(conn: Connection, payload: Message): void {
    this.assertAlive(conn);
    const socket = conn.socket;
    const data = JSON.stringify(payload);
    if (
      !socket ||
      socket.readyState !== WebSocket.OPEN ||
      Buffer.byteLength(data) > MAX_WIRE ||
      socket.bufferedAmount + Buffer.byteLength(data) > MAX_BUFFER
    ) {
      this.fail(conn);
      throw failure();
    }
    socket.send(data, (error) => {
      if (error) this.fail(conn);
    });
  }
  private pendingAck(
    conn: Connection,
    key: string,
    message: Message,
  ): Promise<void> {
    if (conn.pending.has(key)) return Promise.reject(failure());
    return new Promise<void>((resolve, reject) => {
      const timer = setTimeout(() => {
        conn.pending.delete(key);
        this.fail(conn);
        reject(failure());
      }, ACK_MS);
      conn.pending.set(key, {
        resolve: () => {
          clearTimeout(timer);
          conn.pending.delete(key);
          resolve();
        },
        reject: () => {
          clearTimeout(timer);
          conn.pending.delete(key);
          reject(failure());
        },
        timer,
      });
      try {
        this.send(conn, message);
      } catch {
        conn.pending.get(key)?.reject();
      }
    });
  }
  private ack(conn: Connection, key: string): void {
    conn.pending.get(key)?.resolve();
  }
  private receive(conn: Connection, raw: WebSocket.RawData): void {
    if (!conn.alive) return;
    try {
      if (Buffer.byteLength(raw.toString()) > MAX_WIRE) throw failure();
      const event: unknown = JSON.parse(raw.toString());
      if (!record(event) || typeof event.type !== "string") throw failure();
      if (event.type === "error") {
        this.cancelError(conn, event);
        return;
      }
      if (event.type === "session.updated") {
        if (conn.ready && conn.contextUpdates.length) {
          const expected = conn.contextUpdates.shift()!;
          if (!effectiveMatches(event.session, expected)) throw failure();
          return;
        }
        if (
          conn.ready ||
          !effectiveMatches(
            event.session,
            fixedConfig(this.config!, this.route === "integration"),
          )
        )
          throw failure();
        this.ack(conn, "setup");
        return;
      }
      if (!conn.ready || (!conn.bound && !this.config?.textOnly)) return;
      this.event(conn, event);
    } catch {
      this.fail(conn);
    }
  }
  private retirementTarget(
    conn: Connection,
    response = conn.retirement.target?.response,
  ) {
    if (!conn.bound || !response) throw failure();
    return {
      attachment: conn.retirement.attachment,
      operation: conn.bound,
      response,
    };
  }
  private progress(
    conn: Connection,
    event: Parameters<typeof progressRetirement>[1],
  ) {
    const result = progressRetirement(conn.retirement, event);
    conn.retirement = result.state;
    if (conn.retirementTimer) clearTimeout(conn.retirementTimer);
    conn.retirementTimer = null;
    // The cancel/reconcile caller returns between these stages. Bound that
    // handoff too, without holding cancellation open for the caller's cursor.
    if (result.state.phase === "pending-history") {
      const deadline = result.state.deadline;
      if (deadline === null) throw failure();
      const target = result.state.target;
      conn.retirementTimer = setTimeout(
        () => {
          if (
            !conn.alive ||
            conn.retirement.phase !== "pending-history" ||
            conn.retirement.deadline !== deadline ||
            conn.retirement.target !== target
          )
            return;
          try {
            if (!target) throw failure();
            this.progress(conn, {
              type: "expire",
              target,
              phase: "pending-history",
              deadline,
              now: Date.now(),
            });
          } catch {
            this.fail(conn);
          }
        },
        Math.max(0, deadline - Date.now()),
      );
    }
    return result.effect;
  }
  private async retirementEffects(
    conn: Connection,
    effect: RetirementEffect | null,
  ): Promise<void> {
    while (effect) {
      const current = effect;
      if (
        !conn.alive ||
        this.active !== conn ||
        conn.bound !== current.target.operation ||
        conn.retirement.effect !== current
      )
        throw failure();
      if (current.kind === "cancel") {
        await this.pendingAck(conn, `cancel:${current.target.response}`, {
          type: "response.cancel",
          event_id: current.id,
          response_id: current.target.response,
        });
      } else {
        if (!current.audio) throw failure();
        await this.truncate(
          conn,
          current.audio.itemId,
          current.audio.contentIndex,
          current.playedSamples,
        );
      }
      if (
        !conn.alive ||
        this.active !== conn ||
        conn.bound !== current.target.operation ||
        conn.retirement.effect !== current
      )
        throw failure();
      effect = this.progress(conn, {
        type: "complete",
        effect: current,
        now: Date.now(),
      });
    }
  }
  private cancelError(conn: Connection, event: Message): void {
    const error = event.error;
    if (
      !conn.ready ||
      !safeId(event.event_id) ||
      !record(error) ||
      error.type !== "invalid_request_error" ||
      error.code !== "response_cancel_not_active" ||
      typeof error.message !== "string" ||
      (error.param !== undefined &&
        error.param !== null &&
        typeof error.param !== "string") ||
      !safeId(error.event_id)
    )
      throw failure();
    this.progress(conn, {
      type: "expected-error",
      eventId: error.event_id,
      now: Date.now(),
    });
    // Expected error evidence never acknowledges terminal or history effects.
  }
  private event(conn: Connection, event: Message): void {
    const type = event.type;
    if (this.config?.textOnly) {
      const pending = this.textRequest;
      if (type === "response.created") {
        if (!pending || !record(event.response) || !safeId(event.response.id))
          throw failure();
        pending.response = event.response.id;
        pending.timing.created ??= performance.now();
      } else if (
        type === "response.function_call_arguments.delta" &&
        pending?.onArguments
      ) {
        if (
          !pending.tool ||
          !pending.response ||
          event.response_id !== pending.response ||
          !safeId(event.item_id) ||
          typeof event.delta !== "string" ||
          (pending.argumentItem !== null &&
            pending.argumentItem !== event.item_id) ||
          pending.arguments.length + event.delta.length > 16000
        )
          throw failure();
        pending.timing.firstArguments ??= performance.now();
        pending.argumentItem = event.item_id;
        pending.arguments += event.delta;
        pending.onArguments(pending.arguments);
      } else if (type === "response.done") {
        if (
          !pending ||
          !record(event.response) ||
          event.response.id !== pending.response ||
          event.response.status !== "completed" ||
          !Array.isArray(event.response.output)
        )
          throw failure();
        const calls = event.response.output.filter(
          (item: unknown) => record(item) && item.type === "function_call",
        );
        const text = pending.tool
          ? calls.length === 1 &&
            calls[0].name === pending.tool &&
            typeof calls[0].arguments === "string"
            ? calls[0].arguments
            : ""
          : event.response.output
              .flatMap((item: unknown) =>
                record(item) && Array.isArray(item.content) ? item.content : [],
              )
              .filter(
                (c: unknown) =>
                  record(c) &&
                  (c.type === "output_text" || c.type === "text") &&
                  typeof c.text === "string",
              )
              .map((c: { text: string }) => c.text)
              .join("");
        if (!text || text.length > 16000) throw failure();
        if (
          pending.onArguments &&
          pending.arguments &&
          (!text.startsWith(pending.arguments) ||
            (pending.argumentItem !== null &&
              calls[0]?.id !== pending.argumentItem))
        )
          throw failure();
        if (pending.tool && !pending.isolated)
          this.send(conn, {
            type: "conversation.item.create",
            item: {
              type: "function_call_output",
              call_id: calls[0].call_id,
              output: "Direction received; await next scenario update.",
            },
          });
        this.textRequest = null;
        pending.cleanup();
        this.logTextTiming(pending, "success");
        pending.resolve(text);
      } else if (type === "error") throw failure();
      return;
    }
    if (type === "input_audio_buffer.cleared") {
      this.ack(conn, "clear");
      return;
    }
    if (
      type === "input_audio_buffer.committed" &&
      this.route === "integration"
    ) {
      if (!safeId(event.item_id)) throw failure();
      conn.committedInput = event.item_id;
      return;
    }
    if (type === "response.created") {
      if (retiring(conn.retirement)) throw failure();
      const response = event.response;
      if (
        !record(response) ||
        !safeId(response.id) ||
        !this.nativeResponse(conn.bound!, response.id)
      )
        throw failure();
      conn.responseId = response.id;
      conn.responseRequested = false;
      conn.integrationAssistantItem = undefined;
      conn.integrationItemChanged = false;
      conn.transcriptText = "";
      this.progress(conn, {
        type: "start",
        target: this.retirementTarget(conn, response.id),
      });
      conn.pendingTools = 0;
      conn.toolOutputs = [];
      conn.toolOutputBytes = 0;
      conn.continuationEarned = false;
      conn.continuationSent = false;
      conn.generationAccepted = false;
      conn.retiredResponseId = null;
      conn.output = null;
      conn.calls.clear();
      return;
    }
    const responseId = record(event.response)
      ? event.response.id
      : event.response_id;
    if (
      this.route === "integration" &&
      (type === "conversation.item.added" ||
        (type === "response.output_item.added" &&
          responseId === conn.retirement.target?.response))
    ) {
      const item = event.item;
      if (
        conn.retirement.target &&
        record(item) &&
        item.type === "message" &&
        item.role === "assistant" &&
        safeId(item.id)
      )
        this.observeIntegrationAssistantItem(conn, item.id);
      return;
    }
    if (type === "response.done") {
      if (!safeId(responseId)) return;
      const retirement = retiring(conn.retirement);
      if (
        responseId !==
        (retirement ? conn.retirement.target?.response : conn.responseId)
      )
        return;
      if (
        !record(event.response) ||
        (event.response.status !== "completed" &&
          !(retirement && event.response.status === "cancelled"))
      )
        throw failure();
      const terminal = terminalAudio(
        event.response.output,
        event.response.status === "completed",
      );
      if (!retirement) {
        if (terminal.length > 1) throw failure();
        if (terminal.length === 1) {
          if (
            !conn.output ||
            conn.output.itemId !== terminal[0].itemId ||
            conn.output.contentIndex !== terminal[0].contentIndex
          )
            throw failure();
        } else if (conn.output) throw failure();
      }
      this.progress(conn, {
        type: "terminal",
        target: this.retirementTarget(conn, responseId),
        audio: terminal,
        completed: event.response.status === "completed",
      });
      if (retirement) {
        this.ack(conn, `cancel:${responseId}`);
        return;
      }
      if (conn.output) {
        conn.output.generationDone = true;
        this.confirmGeneration(conn);
        this.drain(conn);
      } else {
        if (!this.nativeGenerationDone(conn.bound!, responseId))
          throw failure();
        conn.generationAccepted = true;
        this.flushToolResults(conn, responseId);
      }
      return;
    }
    if (type === "conversation.item.truncated") {
      const effect = conn.retirement.effect;
      if (!effect || effect.kind !== "truncate") return;
      if (
        !safeId(event.item_id) ||
        !Number.isSafeInteger(event.content_index) ||
        (event.content_index as number) < 0 ||
        !Number.isSafeInteger(event.audio_end_ms) ||
        (event.audio_end_ms as number) < 0
      )
        throw failure();
      if (
        effect.audio?.itemId !== event.item_id ||
        effect.audio.contentIndex !== event.content_index ||
        pcmSamplesToMs(effect.playedSamples) !== event.audio_end_ms
      )
        return;
      const key = `truncate:${event.item_id}:${event.content_index}:${event.audio_end_ms}`;
      this.ack(conn, key);
      return;
    }
    if (retiring(conn.retirement)) {
      if (
        (type === "response.output_audio.delta" ||
          type === "response.audio.delta" ||
          type === "response.output_audio.done" ||
          type === "response.audio.done") &&
        responseId === conn.retirement.target?.response
      ) {
        if (
          !safeId(event.item_id) ||
          !Number.isSafeInteger(event.content_index) ||
          (event.content_index as number) < 0
        )
          throw failure();
        const identity = {
          itemId: event.item_id,
          contentIndex: event.content_index as number,
        };
        this.progress(conn, {
          type: "evidence",
          target: this.retirementTarget(conn),
          audio: identity,
        });
      }
      return;
    }
    if (type === "response.output_item.done") {
      const item = event.item;
      const currentResponse = conn.responseId;
      if (
        !safeId(responseId) ||
        !safeId(currentResponse) ||
        responseId !== currentResponse ||
        !record(item) ||
        item.type !== "function_call" ||
        item.status !== "completed" ||
        !safeId(item.call_id) ||
        !safeId(item.name) ||
        typeof item.arguments !== "string" ||
        item.arguments.length > MAX_WIRE ||
        conn.calls.has(item.call_id)
      )
        return;
      if (conn.calls.size >= MAX_TOOL_CALLS) throw failure();
      let args: unknown;
      try {
        args = JSON.parse(item.arguments);
      } catch {
        throw failure();
      }
      conn.calls.add(item.call_id);
      conn.pendingTools++;
      const callId = item.call_id;
      const transient = isReadOnlyTool(item.name);
      if (transient) {
        if (!safeId(item.id)) throw failure();
        conn.queryItems.add(item.id);
      }
      const operationId = conn.bound!;
      void this.nativeTool({
        operationId,
        responseId: currentResponse,
        callId,
        name: item.name,
        arguments: args,
      }).then(
        (result) => {
          conn.pendingTools--;
          if (
            !result ||
            !conn.alive ||
            conn.bound !== operationId ||
            currentResponse !== conn.responseId ||
            !conn.ready ||
            retiring(conn.retirement)
          ) {
            this.flushToolResults(conn, currentResponse);
            return;
          }
          try {
            if (
              typeof result.output !== "string" ||
              Buffer.byteLength(result.output) > MAX_WIRE ||
              conn.toolOutputBytes + Buffer.byteLength(result.output) >
                MAX_BUFFER
            )
              throw failure();
            conn.toolOutputs.push({
              callId,
              output: result.output,
              transient,
            });
            conn.toolOutputBytes += Buffer.byteLength(result.output);
            conn.continuationEarned ||= result.continueResponse;
            this.flushToolResults(conn, currentResponse);
          } catch {
            this.fail(conn);
          }
        },
        () => this.fail(conn),
      );
      return;
    }
    if (
      type === "response.output_audio.delta" ||
      type === "response.audio.delta"
    ) {
      if (responseId !== conn.responseId || !conn.responseId) return;
      if (
        !safeId(event.item_id) ||
        !Number.isSafeInteger(event.content_index) ||
        (event.content_index as number) < 0 ||
        typeof event.delta !== "string" ||
        !/^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$/.test(
          event.delta,
        )
      )
        throw failure();
      const pcm = Buffer.from(event.delta, "base64");
      if (!pcm.length || pcm.length % 2) throw failure();
      if (this.route === "integration")
        this.observeIntegrationAssistantItem(conn, event.item_id);
      let output = conn.output;
      if (!output)
        output = conn.output = {
          responseId: responseId as string,
          itemId: event.item_id as string,
          contentIndex: event.content_index as number,
          samples: 0,
          delivered: 0,
          queue: [],
          queuedBytes: 0,
          finalReceived: false,
          finalEmitted: false,
          generationDone: false,
          generationEmitted: false,
          timer: null,
          deadline: null,
          pacingRetired: false,
          dispatching: false,
        };
      if (
        !output ||
        output.finalReceived ||
        output.itemId !== event.item_id ||
        output.contentIndex !== event.content_index ||
        output.samples + pcm.length / 2 > MAX_SAMPLES ||
        output.queuedBytes + pcm.length > MAX_BUFFER
      )
        throw failure();
      output.samples += pcm.length / 2;
      output.queuedBytes += pcm.length;
      output.queue.push(pcm);
      this.drain(conn);
      return;
    }
    if (
      type === "response.output_audio.done" ||
      type === "response.audio.done"
    ) {
      // Like audio deltas and response terminals, a retired response's late
      // audio completion has no authority over the current output.
      if (!safeId(responseId)) throw failure();
      if (responseId !== conn.responseId) return;
      if (
        !conn.output ||
        event.item_id !== conn.output.itemId ||
        event.content_index !== conn.output.contentIndex
      )
        throw failure();
      if (conn.output.finalReceived) throw failure();
      conn.output.finalReceived = true;
      if (conn.retirement.terminalCompleted === true)
        this.confirmGeneration(conn);
      this.drain(conn);
      return;
    }
    if (type === "conversation.item.input_audio_transcription.completed") {
      if (
        typeof event.transcript === "string" &&
        (this.route !== "integration" ||
          (conn.committedInput !== undefined &&
            event.item_id === conn.committedInput))
      )
        this.nativeTranscript({
          operationId: conn.bound!,
          responseId: null,
          speaker: "pilot",
          text: event.transcript,
          final: true,
        });
      return;
    }
    if (
      type === "response.output_audio_transcript.delta" ||
      type === "response.output_audio_transcript.done"
    ) {
      if (
        responseId === conn.responseId &&
        typeof (event.delta ?? event.transcript) === "string"
      ) {
        const final = type.endsWith("done");
        const text = (event.delta ?? event.transcript) as string;
        conn.transcriptText = final ? text : conn.transcriptText + text;
        if ([...conn.transcriptText].length > 4096) throw failure();
        this.nativeTranscript({
          operationId: conn.bound!,
          responseId: conn.responseId,
          speaker: "rio",
          text: conn.transcriptText,
          final,
        });
      }
    }
  }
  private observeIntegrationAssistantItem(
    conn: Connection,
    itemId: string,
  ): void {
    const previous = conn.integrationAssistantItem;
    conn.integrationAssistantItem = itemId;
    if (previous === undefined || previous === itemId) return;
    conn.integrationItemChanged = true;
    if (
      retiring(conn.retirement) ||
      (conn.retirement.phase === "settled" &&
        conn.retirement.known &&
        !conn.responseRequested)
    )
      throw failure();
  }
  private confirmGeneration(conn: Connection): void {
    const output = conn.output;
    if (
      !output ||
      !(conn.retirement.terminalCompleted === true) ||
      !output.finalReceived ||
      conn.generationAccepted ||
      !conn.bound ||
      !conn.responseId ||
      output.samples < 1 ||
      conn.retirement.terminal?.length !== 1 ||
      conn.retirement.terminal[0].itemId !== output.itemId ||
      conn.retirement.terminal[0].contentIndex !== output.contentIndex
    )
      return;
    if (
      !this.nativeGenerationDone(conn.bound, conn.responseId, {
        itemId: output.itemId,
        contentIndex: output.contentIndex,
        finalSamples: output.samples,
      })
    )
      throw failure();
    conn.generationAccepted = true;
  }
  private drain(conn: Connection): void {
    const output = conn.output;
    if (!output || output.timer || output.dispatching || !conn.alive) return;
    const current = () =>
      conn.alive &&
      conn.output === output &&
      !!conn.bound &&
      !output.pacingRetired;
    const eligible = () =>
      output.queuedBytes >= FRAME_SAMPLES * 2 ||
      (output.queuedBytes > 0 &&
        (output.finalReceived || output.generationDone));
    const schedule = () => {
      if (!current()) return;
      if (!eligible()) output.deadline = null;
      if (output.queuedBytes && !eligible()) return;
      output.deadline ??= performance.now() + 20;
      output.timer = setTimeout(
        dispatch,
        Math.max(0, output.deadline - performance.now()),
      );
    };
    const dispatch = () => {
      output.timer = null;
      if (!current() || !conn.bound) return;
      output.dispatching = true;
      try {
        let emitted = 0;
        while (eligible() && current()) {
          const frameBytes = Math.min(output.queuedBytes, FRAME_SAMPLES * 2);
          const pcm = Buffer.allocUnsafe(frameBytes);
          let copied = 0;
          while (copied < frameBytes) {
            const chunk = output.queue[0];
            if (!chunk) {
              this.fail(conn);
              return;
            }
            const take = Math.min(chunk.length, frameBytes - copied);
            chunk.copy(pcm, copied, 0, take);
            copied += take;
            if (take === chunk.length) output.queue.shift();
            else output.queue[0] = chunk.subarray(take);
          }
          output.queuedBytes -= frameBytes;
          const startSample = output.delivered;
          output.delivered += pcm.length / 2;
          if (
            !this.nativeAudio({
              operationId: conn.bound,
              responseId: output.responseId,
              itemId: output.itemId,
              contentIndex: output.contentIndex,
              startSample,
              pcm,
            })
          ) {
            this.fail(conn);
            return;
          }
          output.deadline =
            (output.deadline ?? performance.now()) + pcm.length / 2 / 24;
          if (!current()) return;
          emitted += 1;
          if (emitted === 2 || performance.now() < output.deadline) break;
        }
        if (!current()) return;
        if (output.queuedBytes) {
          // Bound overdue work in this turn and discard excess wall-time debt.
          if (emitted === 2 && output.deadline! <= performance.now())
            output.deadline = performance.now() + 20;
          schedule();
        } else {
          output.deadline = null;
          if (output.generationDone && !output.finalReceived) return;
          if (output.finalReceived && !output.finalEmitted) {
            if (
              !this.nativeOutputDone(
                conn.bound,
                output.responseId,
                output.samples,
              )
            ) {
              this.fail(conn);
              return;
            }
            output.finalEmitted = true;
            if (!current()) return;
          }
          if (output.generationDone && !output.generationEmitted) {
            output.generationEmitted = true;
            this.flushToolResults(conn, output.responseId);
          }
        }
      } finally {
        output.dispatching = false;
      }
    };
    schedule();
  }
  private responseOptions(directive: ProviderResponseDirective) {
    if (directive.kind !== "speech") throw failure();
    return { output_modalities: ["audio"], tool_choice: "none" };
  }
  private flushToolResults(conn: Connection, responseId: string): void {
    if (
      !conn.alive ||
      !conn.ready ||
      !conn.bound ||
      retiring(conn.retirement) ||
      conn.responseId !== responseId ||
      !(conn.retirement.terminalCompleted === true) ||
      !conn.generationAccepted ||
      conn.pendingTools !== 0 ||
      conn.continuationSent ||
      conn.retiredResponseId !== responseId
    )
      return;
    conn.continuationSent = true;
    try {
      for (const result of conn.toolOutputs) {
        const id = result.transient ? `query_${randomUUID()}` : undefined;
        if (id) conn.queryItems.add(id);
        this.send(conn, {
          type: "conversation.item.create",
          item: {
            type: "function_call_output",
            ...(id ? { id } : {}),
            call_id: result.callId,
            output: result.output,
          },
        });
      }
      conn.toolOutputs = [];
      conn.toolOutputBytes = 0;
      if (conn.continuationEarned) {
        if (this.route === "integration") conn.responseRequested = true;
        this.send(conn, {
          type: "response.create",
        });
      }
      conn.responseId = null;
      if (this.route === "integration") this.responseDone();
    } catch {
      this.fail(conn);
    }
  }
  private logTextTiming(
    pending: NonNullable<OpenAIProvider["textRequest"]>,
    outcome: "success" | "failure" | "cancelled" | "timeout",
  ): void {
    const t = pending.timing;
    const settled = performance.now();
    const afterEnqueue = (value: number | null) =>
      value === null || t.enqueue === null ? null : value - t.enqueue;
    try {
      textTimingLog.debug(
        {
          ...t.correlation,
          requestId: t.requestId,
          tool: pending.tool ?? null,
          isolated: pending.isolated,
          startedAtMonotonicMs: t.started,
          enqueueAtMonotonicMs: t.enqueue,
          settledAtMonotonicMs: settled,
          enqueueAfterStartMs:
            t.enqueue === null ? null : t.enqueue - t.started,
          responseCreatedAfterEnqueueMs: afterEnqueue(t.created),
          firstArgumentsAfterEnqueueMs: afterEnqueue(t.firstArguments),
          firstArgumentsAfterCreatedMs:
            t.created === null || t.firstArguments === null
              ? null
              : t.firstArguments - t.created,
          settledAfterEnqueueMs: afterEnqueue(settled),
          inputBytes: t.inputBytes,
          instructionsBytes: t.instructionsBytes,
          toolsBytes: t.toolsBytes,
          outcome,
        },
        "Text request timing",
      );
    } catch {
      /* Observability never changes transport or cancellation. */
    }
  }
  private fail(conn: Connection, setupError = failure()): void {
    if (this.textRequest?.connection === conn) {
      const pending = this.textRequest;
      this.textRequest = null;
      pending.cleanup();
      this.logTextTiming(pending, pending.timing.outcome);
      pending.reject(failure());
    }
    if (!conn.alive) return;
    conn.alive = false;
    conn.ready = false;
    conn.toolOutputs = [];
    conn.toolOutputBytes = 0;
    conn.continuationEarned = false;
    if (conn.deadline) clearTimeout(conn.deadline);
    if (conn.output?.timer) clearTimeout(conn.output.timer);
    conn.request?.destroy();
    conn.request = null;
    conn.socket?.terminate();
    for (const pending of conn.pending.values()) {
      clearTimeout(pending.timer);
      pending.reject();
    }
    conn.pending.clear();
    this.progress(conn, {
      type: "close",
      attachment: conn.retirement.attachment,
    });
    conn.setupReject?.(setupError);
    conn.setupReject = null;
    if (this.active === conn) {
      this.active = null;
      this.state = "idle";
      this.health(false);
    }
  }
  async disconnect(): Promise<void> {
    if (this.active) this.fail(this.active);
  }
  getStatus() {
    return {
      state: this.state,
      error: this.state === "idle" ? "OPENAI_DISCONNECTED" : null,
    };
  }
  getIsResponding() {
    return !!(this.active?.responseId || this.active?.responseRequested);
  }
  bindNativeOperation(operationId: string): void {
    const conn = this.active;
    if (!conn?.ready || conn.bound || !safeId(operationId)) throw failure();
    conn.bound = operationId;
  }
  notifyNativeResponseRetired(operationId: string, responseId: string): void {
    const conn = this.active;
    if (
      !conn?.alive ||
      !conn.ready ||
      conn.bound !== operationId ||
      conn.responseId !== responseId ||
      retiring(conn.retirement) ||
      conn.continuationSent
    )
      return;
    conn.retiredResponseId = responseId;
    this.flushToolResults(conn, responseId);
  }
  updateContext(context: ProviderContext): void {
    const conn = this.active;
    if (!conn) return;
    conn.context = context;
    if (!conn.ready || (!conn.bound && !this.config?.textOnly)) return;
    const text = JSON.stringify({
      channel: context.channel,
      state: context.state ?? null,
    });
    if (text.length > 8192) {
      this.fail(conn);
      throw failure();
    }
    if (!Object.hasOwn(context, "binding")) {
      this.send(conn, {
        type: "conversation.item.create",
        item: {
          type: "message",
          role: "system",
          content: [{ type: "input_text", text }],
        },
      });
      return;
    }
    for (const itemId of conn.queryItems)
      this.send(conn, { type: "conversation.item.delete", item_id: itemId });
    conn.queryItems.clear();
    if (conn.contextUpdates.length >= 16) {
      this.fail(conn);
      throw failure();
    }
    const instructions = `${this.config?.instructions ?? ""}\n\n${text}\nEarlier discussion is historical; current facts come only from this baseline.`;
    const session = {
      ...fixedConfig(this.config!, this.route === "integration"),
      instructions,
      ...(context.readOnlyTools
        ? {
            tools: [
              ...this.config!.tools.filter(
                (tool) => !isReadOnlyTool(tool.name),
              ),
              ...context.readOnlyTools,
            ],
          }
        : {}),
    };
    conn.contextUpdates.push(session);
    // Retain the exact dynamic tool list with this baseline's expected echo.
    this.send(conn, { type: "session.update", session });
  }
  appendNativeInput(audio: Buffer): void {
    const conn = this.active;
    if (!conn?.ready || !conn.bound || conn.awaitingClear) throw failure();
    if (
      !Buffer.isBuffer(audio) ||
      audio.length % 2 ||
      conn.staged + audio.length > MAX_BUFFER
    )
      throw failure();
    if (audio.length) {
      this.send(conn, {
        type: "input_audio_buffer.append",
        audio: audio.toString("base64"),
      });
      conn.staged += audio.length;
    }
  }
  commitNativeText(turn: NativeTurnIdentity, text: string): void {
    const conn = this.active;
    if (
      !conn?.ready ||
      conn.bound !== turn.operationId ||
      conn.awaitingClear ||
      retiring(conn.retirement) ||
      conn.staged ||
      this.config?.textOnly ||
      !Number.isSafeInteger(turn.utteranceId) ||
      turn.utteranceId < 1 ||
      !Number.isSafeInteger(turn.authorityEpoch) ||
      turn.authorityEpoch < 1 ||
      typeof text !== "string" ||
      text.length > 4096
    )
      throw failure();
    this.send(conn, {
      type: "conversation.item.create",
      item: {
        type: "message",
        role: "user",
        content: [
          {
            type: "input_text",
            text: text || "[Current PTT contained no usable speech]",
          },
        ],
      },
    });
    this.send(conn, {
      type: "response.create",
      response: this.responseOptions({ kind: "speech" }),
    });
  }
  commitNativeInput(): void {
    const conn = this.active;
    if (!conn?.ready || !conn.bound || conn.awaitingClear) throw failure();
    if (!conn.staged) return;
    conn.staged = 0;
    if (this.route === "integration") {
      conn.committedInput = undefined;
      conn.responseRequested = true;
    }
    this.send(conn, { type: "input_audio_buffer.commit" });
    this.send(conn, {
      type: "response.create",
      ...(this.config?.initialResponse
        ? { response: this.responseOptions(this.config.initialResponse) }
        : {}),
    });
  }
  async discardNativeInput(): Promise<void> {
    const conn = this.active;
    if (!conn?.ready) return;
    conn.staged = 0;
    conn.awaitingClear = true;
    try {
      await this.pendingAck(conn, "clear", {
        type: "input_audio_buffer.clear",
      });
    } finally {
      conn.awaitingClear = false;
    }
  }
  async cancelNativeResponse(responseId: string): Promise<void> {
    const conn = this.active;
    if (
      !conn?.alive ||
      !conn.ready ||
      !conn.bound ||
      !safeId(responseId) ||
      (this.route === "integration" && conn.integrationItemChanged) ||
      (conn.responseId !== responseId &&
        !(
          this.route === "integration" &&
          !conn.responseId &&
          !conn.responseRequested &&
          conn.retirement.target?.response === responseId
        ))
    )
      throw failure();
    if (retiring(conn.retirement)) {
      this.fail(conn);
      throw failure();
    }
    conn.toolOutputs = [];
    conn.toolOutputBytes = 0;
    conn.continuationEarned = false;
    if (conn.output?.timer) clearTimeout(conn.output.timer);
    if (conn.output) {
      conn.output.queue = [];
      conn.output.queuedBytes = 0;
      conn.output.timer = null;
      conn.output.deadline = null;
      conn.output.pacingRetired = true;
    }
    try {
      const effect = this.progress(conn, {
        type: "reserve",
        target: this.retirementTarget(conn, responseId),
        effectId: randomUUID(),
        now: Date.now(),
        known: conn.output
          ? {
              itemId: conn.output.itemId,
              contentIndex: conn.output.contentIndex,
            }
          : null,
        delivered: conn.output?.delivered ?? 0,
      });
      await this.retirementEffects(conn, effect);
      if (!conn.alive || this.active !== conn) throw failure();
      // Only validated settlement or the caller's measured-history handoff
      // confirms this stage. Attachment closure cannot confirm cancellation.
      if (
        conn.retirement.phase !== "settled" &&
        conn.retirement.phase !== "pending-history"
      )
        throw failure();
      conn.responseId = null;
    } catch {
      this.fail(conn);
      throw failure();
    }
  }
  async reconcileNativeHistory(
    itemId: string,
    contentIndex: number,
    playedSamples: number,
  ): Promise<boolean> {
    const conn = this.active;
    if (!conn?.ready) return false;
    try {
      const effect = this.progress(conn, {
        type: "reconcile",
        target: this.retirementTarget(conn),
        audio: { itemId, contentIndex },
        playedSamples,
        effectId: randomUUID(),
        now: Date.now(),
      });
      await this.retirementEffects(conn, effect);
      return (
        conn.alive &&
        this.active === conn &&
        conn.retirement.phase === "settled"
      );
    } catch {
      this.fail(conn);
      return false;
    }
  }
  private truncate(
    conn: Connection,
    itemId: string,
    contentIndex: number,
    playedSamples: number,
  ): Promise<void> {
    const audioEndMs = pcmSamplesToMs(playedSamples);
    return this.pendingAck(
      conn,
      `truncate:${itemId}:${contentIndex}:${audioEndMs}`,
      {
        type: "conversation.item.truncate",
        item_id: itemId,
        content_index: contentIndex,
        audio_end_ms: audioEndMs,
      },
    );
  }
  submitTurn(_text?: string): void {
    throw failure();
  }
  interrupt(): void {
    const id = this.active?.responseId;
    // Cancellation owns failure/health reporting for its captured attachment.
    if (id) void this.cancelNativeResponse(id).catch(() => {});
  }
  abortInput(): void {
    void this.discardNativeInput();
  }
  onHealth(callback: (connected: boolean) => void): void {
    this.health = callback;
  }
  onTranscript(_callback: (text: string, final: boolean) => void): void {}
  onResponseText(_callback: (text: string, final: boolean) => void): void {}
  onResponseDone(callback: () => void): void {
    this.responseDone = callback;
  }
  onToolProposal(
    _callback: (
      proposal: ProviderToolProposal,
    ) => Promise<ProviderToolResult | null>,
  ): void {}
  onNativeToolProposal(
    callback: (
      proposal: NativeToolProposal,
    ) => Promise<ProviderToolResult | null>,
  ): void {
    this.nativeTool = callback;
  }
  onNativeAudio(callback: (event: NativeAudioEvent) => boolean): void {
    this.nativeAudio = callback;
  }
  onNativeResponse(
    callback: (operationId: string, responseId: string) => boolean,
  ): void {
    this.nativeResponse = callback;
  }
  onNativeGenerationDone(
    callback: (
      operationId: string,
      responseId: string,
      output?: { itemId: string; contentIndex: number; finalSamples: number },
    ) => boolean,
  ): void {
    this.nativeGenerationDone = callback;
  }
  onNativeOutputDone(
    callback: (
      operationId: string,
      responseId: string,
      finalSamples: number,
    ) => boolean,
  ): void {
    this.nativeOutputDone = callback;
  }
  onNativeTranscript(
    callback: (event: NativeTranscriptEvent) => boolean,
  ): void {
    this.nativeTranscript = callback;
  }
}

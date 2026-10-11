import { randomUUID } from "node:crypto";
import type { ClientRequest, IncomingMessage, RequestOptions } from "node:http";
import https from "node:https";
import WebSocket from "ws";
import { readAccessToken } from "./openai-credentials";
import type {
  ConversationProvider,
  NativeAudioEvent,
  NativeConversationProvider,
  NativeToolProposal,
  NativeTranscriptEvent,
  ProviderContext,
  ProviderSessionConfig,
  ProviderToolProposal,
  ProviderToolResult,
} from "./provider";

const MINT_URL = "https://api.openai.com/v1/realtime/client_secrets";
const MODEL = "gpt-realtime-2.1";
const SETUP_MS = 9_000;
const ACK_MS = 1_000;
const MAX_WIRE = 65_536;
const MAX_BUFFER = 2 * 1024 * 1024;
const MAX_SAMPLES = 1_440_000;
const FRAME_SAMPLES = 480;
const MAX_TOOL_CALLS = 64;
const MAX_CANCEL_REQUESTS = 64;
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
const fixedConfig = (config: ProviderSessionConfig) => ({
  type: "realtime",
  model: MODEL,
  instructions: config.instructions,
  tools: config.tools,
  audio: {
    input: {
      format: { type: "audio/pcm", rate: 24000 },
      transcription: null,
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
    output.voice === "marin"
  );
}
type Message = Record<string, unknown>;
type AudioIdentity = { itemId: string; contentIndex: number };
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
type CancelRequest = {
  responseId: string;
  expiresAt: number;
  errorSeen: boolean;
  completed: boolean | null;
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
  canceling: string | null;
  cancelRequests: Map<string, CancelRequest>;
  cancelEvidence: AudioIdentity[];
  cancelTerminal: AudioIdentity[] | null;
  responseDone: boolean;
  terminalAudio: AudioIdentity[] | null;
  pendingTools: number;
  toolOutputs: Array<{ callId: string; output: string }>;
  toolOutputBytes: number;
  continuationEarned: boolean;
  continuationSent: boolean;
  generationAccepted: boolean;
  retiredResponseId: string | null;
  staged: number;
  awaitingClear: boolean;
  calls: Set<string>;
  context: ProviderContext;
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
  private active: Connection | null = null;
  private connecting: Promise<void> | null = null;
  private state = "idle";
  private health: (connected: boolean) => void = () => {};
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
      canceling: null,
      cancelRequests: new Map(),
      cancelEvidence: [],
      cancelTerminal: null,
      responseDone: false,
      terminalAudio: null,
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
                session: fixedConfig(this.config!),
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
        } catch {
          this.fail(conn);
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
        if (
          conn.ready ||
          !effectiveMatches(event.session, fixedConfig(this.config!))
        )
          throw failure();
        this.ack(conn, "setup");
        return;
      }
      if (!conn.ready || !conn.bound) return;
      this.event(conn, event);
    } catch {
      this.fail(conn);
    }
  }
  private pruneCancelRequests(conn: Connection): void {
    for (const [id, request] of conn.cancelRequests) {
      if (request.expiresAt <= Date.now()) conn.cancelRequests.delete(id);
    }
  }
  private cancelError(conn: Connection, event: Message): void {
    this.pruneCancelRequests(conn);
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
    const request = conn.cancelRequests.get(error.event_id);
    if (!request || request.errorSeen || request.completed === false)
      throw failure();
    request.errorSeen = true;
    // This error acknowledges no history. Only the matching terminal can
    // resolve the pending cancellation, whose original deadline still applies.
  }
  private event(conn: Connection, event: Message): void {
    const type = event.type;
    if (type === "input_audio_buffer.cleared") {
      this.ack(conn, "clear");
      return;
    }
    if (type === "response.created") {
      if (conn.canceling) throw failure();
      const response = event.response;
      if (
        !record(response) ||
        !safeId(response.id) ||
        !this.nativeResponse(conn.bound!, response.id)
      )
        throw failure();
      conn.responseId = response.id;
      conn.responseDone = false;
      conn.terminalAudio = null;
      conn.pendingTools = 0;
      conn.toolOutputs = [];
      conn.toolOutputBytes = 0;
      conn.continuationEarned = false;
      conn.continuationSent = false;
      conn.generationAccepted = false;
      conn.retiredResponseId = null;
      conn.output = null;
      conn.cancelEvidence = [];
      conn.cancelTerminal = null;
      conn.calls.clear();
      return;
    }
    const responseId = record(event.response)
      ? event.response.id
      : event.response_id;
    if (type === "response.done") {
      if (!safeId(responseId) || responseId !== conn.responseId) return;
      if (
        record(event.response) &&
        (event.response.status === "cancelled" ||
          (conn.canceling === responseId &&
            event.response.status === "completed"))
      ) {
        // Natural completion can win the wire race after local retirement.
        // Its terminal identity still reconciles history; it must not restore
        // generation admission or deliver the retired output.
        conn.cancelTerminal = terminalAudio(
          event.response.output,
          event.response.status === "completed",
        );
        for (const request of conn.cancelRequests.values()) {
          if (request.responseId !== responseId || request.completed !== null)
            continue;
          request.completed = event.response.status === "completed";
          if (request.errorSeen && !request.completed) throw failure();
        }
        this.ack(conn, `cancel:${responseId}`);
        return;
      }
      if (
        !record(event.response) ||
        event.response.status !== "completed" ||
        conn.responseDone
      )
        throw failure();
      const terminal = terminalAudio(event.response.output, true);
      if (terminal.length > 1) throw failure();
      if (terminal.length === 1) {
        if (
          !conn.output ||
          conn.output.itemId !== terminal[0].itemId ||
          conn.output.contentIndex !== terminal[0].contentIndex
        )
          throw failure();
      } else if (conn.output) throw failure();
      conn.responseDone = true;
      conn.terminalAudio = terminal;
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
      const key = `truncate:${event.item_id}:${event.content_index}:${event.audio_end_ms}`;
      this.ack(conn, key);
      return;
    }
    if (conn.canceling) {
      if (
        (type === "response.output_audio.delta" ||
          type === "response.audio.delta" ||
          type === "response.output_audio.done" ||
          type === "response.audio.done") &&
        responseId === conn.canceling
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
        if (
          conn.cancelTerminal &&
          (conn.cancelTerminal.length !== 1 ||
            conn.cancelTerminal[0].itemId !== identity.itemId ||
            conn.cancelTerminal[0].contentIndex !== identity.contentIndex)
        )
          throw failure();
        if (
          !conn.cancelEvidence.some(
            (known) =>
              known.itemId === identity.itemId &&
              known.contentIndex === identity.contentIndex,
          )
        )
          conn.cancelEvidence.push(identity);
        if (conn.cancelEvidence.length > 1) throw failure();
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
            conn.canceling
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
      if (conn.responseDone) this.confirmGeneration(conn);
      this.drain(conn);
      return;
    }
    if (type === "conversation.item.input_audio_transcription.completed") {
      if (typeof event.transcript === "string")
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
      )
        this.nativeTranscript({
          operationId: conn.bound!,
          responseId: conn.responseId,
          speaker: "rio",
          text: (event.delta ?? event.transcript) as string,
          final: type.endsWith("done"),
        });
    }
  }
  private confirmGeneration(conn: Connection): void {
    const output = conn.output;
    if (
      !output ||
      !conn.responseDone ||
      !output.finalReceived ||
      conn.generationAccepted ||
      !conn.bound ||
      !conn.responseId ||
      output.samples < 1 ||
      conn.terminalAudio?.length !== 1 ||
      conn.terminalAudio[0].itemId !== output.itemId ||
      conn.terminalAudio[0].contentIndex !== output.contentIndex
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
  private flushToolResults(conn: Connection, responseId: string): void {
    if (
      !conn.alive ||
      !conn.ready ||
      !conn.bound ||
      conn.canceling ||
      conn.responseId !== responseId ||
      !conn.responseDone ||
      !conn.generationAccepted ||
      conn.pendingTools !== 0 ||
      conn.continuationSent ||
      conn.retiredResponseId !== responseId
    )
      return;
    conn.continuationSent = true;
    try {
      for (const result of conn.toolOutputs) {
        this.send(conn, {
          type: "conversation.item.create",
          item: {
            type: "function_call_output",
            call_id: result.callId,
            output: result.output,
          },
        });
      }
      conn.toolOutputs = [];
      conn.toolOutputBytes = 0;
      if (conn.continuationEarned) this.send(conn, { type: "response.create" });
      conn.responseId = null;
    } catch {
      this.fail(conn);
    }
  }
  private fail(conn: Connection): void {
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
    conn.cancelRequests.clear();
    conn.setupReject?.(failure());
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
    return !!this.active?.responseId;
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
      conn.canceling ||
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
    if (!conn.ready || !conn.bound) return;
    const text = JSON.stringify({
      channel: context.channel,
      state: context.state ?? null,
    });
    if (text.length > 8192) {
      this.fail(conn);
      throw failure();
    }
    this.send(conn, {
      type: "conversation.item.create",
      item: {
        type: "message",
        role: "system",
        content: [{ type: "input_text", text }],
      },
    });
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
  commitNativeInput(): void {
    const conn = this.active;
    if (!conn?.ready || !conn.bound || conn.awaitingClear) throw failure();
    if (!conn.staged) return;
    conn.staged = 0;
    this.send(conn, { type: "input_audio_buffer.commit" });
    this.send(conn, { type: "response.create" });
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
    if (!conn?.ready || conn.responseId !== responseId) return;
    if (conn.canceling) {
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
    const completed = conn.responseDone;
    if (!completed) conn.canceling = responseId;
    try {
      if (!completed) {
        this.pruneCancelRequests(conn);
        if (conn.cancelRequests.size >= MAX_CANCEL_REQUESTS) throw failure();
        const eventId = randomUUID();
        conn.cancelRequests.set(eventId, {
          responseId,
          expiresAt: Date.now() + ACK_MS,
          errorSeen: false,
          completed: null,
        });
        await this.pendingAck(conn, `cancel:${responseId}`, {
          type: "response.cancel",
          event_id: eventId,
          response_id: responseId,
        });
      }
      if (!conn.alive || this.active !== conn) throw failure();
      const terminal = completed ? conn.terminalAudio : conn.cancelTerminal;
      if (!terminal || terminal.length > 1) {
        // Closure revokes the unknown history before another turn can enter.
        this.fail(conn);
        return;
      }
      const known = conn.output
        ? { itemId: conn.output.itemId, contentIndex: conn.output.contentIndex }
        : null;
      const identities = [
        ...conn.cancelEvidence,
        ...terminal,
        ...(known ? [known] : []),
      ];
      if (
        (identities.length > 0 && terminal.length === 0) ||
        identities.some(
          (value) =>
            terminal.length > 0 &&
            (value.itemId !== terminal[0].itemId ||
              value.contentIndex !== terminal[0].contentIndex),
        )
      ) {
        this.fail(conn);
        return;
      }
      if (
        terminal.length === 1 &&
        (!conn.output || conn.output.delivered === 0)
      ) {
        await this.truncate(
          conn,
          terminal[0].itemId,
          terminal[0].contentIndex,
          0,
        );
      }
      conn.responseId = null;
      conn.canceling = null;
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
    const output = conn?.output;
    if (
      !conn?.ready ||
      !output ||
      output.itemId !== itemId ||
      output.contentIndex !== contentIndex ||
      !Number.isSafeInteger(playedSamples) ||
      playedSamples < 0 ||
      playedSamples > output.delivered
    ) {
      if (conn) this.fail(conn);
      return false;
    }
    try {
      await this.truncate(conn, itemId, contentIndex, playedSamples);
      return true;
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
    const audioEndMs = Math.floor(playedSamples / 24);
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
    if (id) void this.cancelNativeResponse(id);
  }
  abortInput(): void {
    void this.discardNativeInput();
  }
  onHealth(callback: (connected: boolean) => void): void {
    this.health = callback;
  }
  onTranscript(_callback: (text: string, final: boolean) => void): void {}
  onResponseText(_callback: (text: string, final: boolean) => void): void {}
  onResponseDone(_callback: () => void): void {}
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

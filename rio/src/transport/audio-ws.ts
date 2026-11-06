import { WebSocketServer } from "ws";
import { createLogger } from "../logging";
import { decodeBinaryAudioFrame, MSG_TYPE_AUDIO_CAPTURE } from "./binary-audio";
import { resolveBindHost } from "./bind";
import { verifyToken } from "./token";

const log = createLogger("rio:transport-audio");

type AudioServerOptions = {
  port: number;
  token?: string | null;
  onStart?: (
    channel: PttChannelContext | null,
    identity: AudioInputIdentity | null,
  ) => boolean | undefined;
  onEnd?: () => void;
  onAudio?: (
    audioBuffer: Buffer,
    channel: PttChannelContext | null,
    isLast: boolean,
  ) => void;
};

export type AudioInputIdentity = {
  sessionId: number | string;
  pttStartMs: number | null;
};

/** Mirrors Rust PttTxSlot enum variants. */
export type PttChannel = "TX1" | "TX2" | "TX3" | "TX4";

/** Mirrors Rust RecipientType enum variants. */
export type RecipientType = "Radio" | "Ics" | "SystemAgent";

/** Mirrors Rust PttChannelContext — resolved channel with radio/recipient info. */
export interface PttChannelContext {
  channel: PttChannel;
  radio_name: string | null;
  frequency_mhz: number | null;
  recipient: string | null;
  recipient_type: RecipientType;
  recipient_category: string | null; // Required — matches Rust struct + ptt-start.schema.json
  is_fallback?: boolean; // TS-only; true = Vosk failed, recovering via cloud STT
}

/** Mirrors Rust FallbackContext — sent when Vosk recognition fails. */
export interface FallbackAudioMessage {
  type: "fallback_audio";
  session_id: string;
  recipient_class: string;
}

type AudioMessage = {
  audio_chunk: number[];
  context: Record<string, unknown> | null;
  ptt_channel: PttChannelContext | null;
  timestamp_ms: number;
  is_last?: boolean;
};

const isAudioMessage = (payload: unknown): payload is AudioMessage => {
  if (!payload || typeof payload !== "object") return false;
  const message = payload as AudioMessage;
  if (!Array.isArray(message.audio_chunk)) return false;
  if (typeof message.timestamp_ms !== "number") return false;
  if (!(message.context === null || typeof message.context === "object"))
    return false;
  if (
    message.ptt_channel !== null &&
    message.ptt_channel !== undefined &&
    typeof message.ptt_channel !== "object"
  )
    return false;
  if (message.is_last !== undefined && typeof message.is_last !== "boolean")
    return false;
  return true;
};

export const formatChannelLog = (ctx: PttChannelContext): string => {
  if (ctx.is_fallback) {
    const rcpt = ctx.recipient ?? "unknown";
    return `Fallback recovery — Vosk miss for ${rcpt}`;
  }
  if (ctx.recipient_type === "SystemAgent") {
    return "Receiving on SystemAgent — Kiki";
  }
  if (ctx.recipient_type === "Ics") {
    return "Receiving on ICS — Intercom";
  }
  const radio = ctx.radio_name ?? "Unknown";
  const freq =
    ctx.frequency_mhz != null ? `${ctx.frequency_mhz} MHz` : "unknown freq";
  const rcpt = ctx.recipient ? `${ctx.recipient}` : "no recipient";
  return `Receiving on ${ctx.channel} — ${radio} ${freq} — ${rcpt}`;
};

export const buildChannelSystemPrompt = (ctx: PttChannelContext): string => {
  if (ctx.is_fallback) {
    const category = ctx.recipient_category ?? "unknown";
    return (
      `Local speech recognition could not interpret the pilot's communication. ` +
      `Transcribe the audio and identify the intended command or communication. ` +
      `Intended recipient class: ${JSON.stringify(category)}. Station and radio are unknown; do not infer either from the class.`
    );
  }
  if (ctx.recipient_type === "SystemAgent") {
    return "Pilot is speaking directly to you (Kiki). This is a casual interaction, not a radio call.";
  }
  if (ctx.recipient_type === "Ics") {
    return "Pilot is on the intercom (ICS). This is internal crew communication, not an external radio call.";
  }
  const radio = ctx.radio_name ?? "unknown radio";
  const freq =
    ctx.frequency_mhz != null
      ? `${ctx.frequency_mhz} MHz`
      : "unknown frequency";
  const rcptLabel = ctx.recipient ?? "an unknown station";
  return `Pilot is transmitting on ${ctx.channel} (${radio} ${freq}) to ${rcptLabel}. Respond as if you are handling this radio communication.`;
};

let currentSessionId: number | string | null = null;
let currentPttStartMs: number | null = null;

export const startAudioServer = (
  options: AudioServerOptions,
): WebSocketServer => {
  const { port, token } = options;
  const host = resolveBindHost();
  const server = new WebSocketServer({ host, port });
  let inputOwner: object | null = null;

  server.on("connection", (socket, req) => {
    if (token) {
      // Auth via query param (?token=) is intentional: WebSocket upgrade requests
      // cannot carry custom headers from all clients. The audio WS client is the
      // Rust desktop process (localhost-only in practice). Consider switching to
      // header-based auth in the future if all clients support it.
      let provided = "";
      try {
        const url = new URL(
          req.url ?? "",
          `http://${req.headers.host ?? "localhost"}`,
        );
        provided = url.searchParams.get("token") ?? "";
      } catch (err) {
        log.warn({ err }, "Audio WS auth failed: malformed URL");
        socket.close(1008, "Unauthorized");
        return;
      }
      if (!verifyToken(token, provided)) {
        log.warn("Audio WS auth failed: invalid token");
        socket.close(1008, "Unauthorized");
        return;
      }
      log.debug("Audio WS auth succeeded");
    }

    let currentChannel: PttChannelContext | null = null;
    let sessionStarted = false;
    let ownsInput = false;
    const owner = {};
    const releaseInput = () => {
      const owned = ownsInput && inputOwner === owner;
      ownsInput = false;
      sessionStarted = false;
      if (inputOwner === owner) inputOwner = null;
      if (owned) options.onEnd?.();
    };
    const sessionOptions: AudioServerOptions = {
      ...options,
      onStart: (channel, identity) => {
        releaseInput();
        sessionStarted = true;
        ownsInput = options.onStart?.(channel, identity) !== false;
        if (ownsInput) inputOwner = owner;
        return ownsInput;
      },
      onAudio: (bytes, channel, final) => {
        // Legacy JSON input can begin on its first chunk; current binary input
        // normally starts with metadata. A timed-out stream cannot restart
        // itself until its final frame or new session metadata.
        if (!sessionStarted && (!final || bytes.length > 0))
          sessionOptions.onStart?.(channel, null);
        if (ownsInput && inputOwner === owner)
          options.onAudio?.(bytes, channel, final);
        if (final) {
          sessionStarted = false;
          ownsInput = false;
          if (inputOwner === owner) inputOwner = null;
        }
      },
    };
    socket.on("close", releaseInput);

    socket.on("message", (data) => {
      if (typeof data === "string") {
        handleTextMessage(data, sessionOptions, (ch) => {
          currentChannel = ch;
        });
        return;
      }

      const buf = Buffer.isBuffer(data)
        ? data
        : Buffer.from(data as ArrayBuffer);

      if (isJsonBuffer(buf)) {
        handleTextMessage(buf.toString(), sessionOptions, (ch) => {
          currentChannel = ch;
        });
        return;
      }

      const decoded = decodeBinaryAudioFrame(buf);
      if (!decoded || decoded.msgType !== MSG_TYPE_AUDIO_CAPTURE) {
        return;
      }

      log.debug(
        { samples: decoded.payload.length / 2 },
        "Received samples (binary)",
      );

      sessionOptions.onAudio?.(
        decoded.payload,
        currentChannel,
        decoded.isFinal,
      );
    });
  });

  log.info({ host, port }, "Audio WS server listening");
  return server;
};

function isJsonBuffer(buf: Buffer): boolean {
  if (buf.length === 0) return false;
  const first = buf[0];
  return first === 0x7b || first === 0x5b; // '{' or '['
}

function handleTextMessage(
  text: string,
  options: AudioServerOptions,
  setChannel: (ch: PttChannelContext | null) => void,
): void {
  let payload: unknown;
  try {
    payload = JSON.parse(text);
  } catch (err) {
    log.warn({ err }, "Failed to parse audio-ws message");
    return;
  }

  if (
    payload &&
    typeof payload === "object" &&
    (payload as { type?: string }).type === "ptt_start"
  ) {
    const pttMsg = payload as {
      ptt_channel?: PttChannelContext;
      session_id?: number;
      ptt_start_ms?: number;
    };
    const channel = pttMsg.ptt_channel ?? null;
    currentSessionId = Number.isSafeInteger(pttMsg.session_id)
      ? (pttMsg.session_id as number)
      : null;
    currentPttStartMs = pttMsg.ptt_start_ms ?? null;
    setChannel(channel);
    options.onStart?.(
      channel,
      currentSessionId === null
        ? null
        : { sessionId: currentSessionId, pttStartMs: currentPttStartMs },
    );
    const latencyMs = Date.now() - (currentPttStartMs ?? Date.now());
    log.info({ sid: currentSessionId, latencyMs }, "PTT start received");
    if (channel) {
      log.info(formatChannelLog(channel));
    }
    return;
  }

  if (
    payload &&
    typeof payload === "object" &&
    (payload as { type?: string }).type === "fallback_audio"
  ) {
    const fallbackMsg = payload as FallbackAudioMessage;
    const synthesizedChannel: PttChannelContext = {
      channel: "TX1",
      radio_name: null,
      frequency_mhz: null,
      recipient: fallbackMsg.recipient_class ?? null,
      recipient_type: "Radio",
      recipient_category: fallbackMsg.recipient_class ?? null,
      is_fallback: true,
    };
    setSessionContext(fallbackMsg.session_id, Date.now());
    setChannel(synthesizedChannel);
    options.onStart?.(
      synthesizedChannel,
      typeof fallbackMsg.session_id === "string" &&
        fallbackMsg.session_id.length > 0
        ? { sessionId: fallbackMsg.session_id, pttStartMs: currentPttStartMs }
        : null,
    );
    log.info(
      { session: fallbackMsg.session_id, class: fallbackMsg.recipient_class },
      "Vosk miss, routing to cloud STT",
    );
    return;
  }

  if (!isAudioMessage(payload)) {
    return;
  }

  if (payload.ptt_channel) {
    log.debug(formatChannelLog(payload.ptt_channel));
  }
  log.debug({ samples: payload.audio_chunk.length }, "Received samples");

  if (options.onAudio) {
    const pcm16 = new Int16Array(payload.audio_chunk);
    const buf = Buffer.from(pcm16.buffer, pcm16.byteOffset, pcm16.byteLength);
    options.onAudio(buf, payload.ptt_channel, payload.is_last ?? false);
  }
}

export function getSessionContext(): {
  sessionId: number | string | null;
  pttStartMs: number | null;
} {
  return { sessionId: currentSessionId, pttStartMs: currentPttStartMs };
}

export const setSessionContext = (
  sessionId: string | number,
  pttStartMs: number,
): void => {
  currentSessionId = sessionId;
  currentPttStartMs = pttStartMs;
};

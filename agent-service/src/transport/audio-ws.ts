import { WebSocketServer } from "ws";
import { decodeBinaryAudioFrame, MSG_TYPE_AUDIO_CAPTURE } from "./binary-audio";

type AudioServerOptions = {
  port: number;
  onAudio?: (audioBuffer: Buffer, channel: PttChannelContext | null, isLast: boolean) => void;
};

/** Mirrors Rust PttChannel enum variants. */
export type PttChannel =
  | "Radio1"
  | "Radio2"
  | "Ics"
  | "JarvisDirect"
  | "ReservedMp";

/** Mirrors Rust RecipientType enum variants. */
export type RecipientType = "Radio" | "Ics" | "JarvisDirect" | "ReservedMp";

/** Mirrors Rust PttChannelContext — resolved channel with radio/recipient info. */
export interface PttChannelContext {
  channel: PttChannel;
  radio_name: string | null;
  frequency_mhz: number | null;
  recipient: string | null;
  recipient_type: RecipientType;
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
  if (!(message.context === null || typeof message.context === "object")) return false;
  if (
    message.ptt_channel !== null &&
    message.ptt_channel !== undefined &&
    typeof message.ptt_channel !== "object"
  )
    return false;
  if (message.is_last !== undefined && typeof message.is_last !== "boolean") return false;
  return true;
};

export const formatChannelLog = (ctx: PttChannelContext): string => {
  if (ctx.recipient_type === "JarvisDirect") {
    return "[Audio] Receiving on JarvisDirect — Jarvis";
  }
  if (ctx.recipient_type === "Ics") {
    return "[Audio] Receiving on ICS — Intercom";
  }
  if (ctx.recipient_type === "ReservedMp") {
    return "[Audio] Receiving on ReservedMp — Multiplayer (reserved)";
  }
  const radio = ctx.radio_name ?? "Unknown";
  const freq = ctx.frequency_mhz != null ? `${ctx.frequency_mhz} MHz` : "unknown freq";
  const rcpt = ctx.recipient ? `${ctx.recipient}` : "no recipient";
  return `[Audio] Receiving on ${ctx.channel} — ${radio} ${freq} — ${rcpt}`;
};

export const buildChannelSystemPrompt = (ctx: PttChannelContext): string => {
  if (ctx.recipient_type === "JarvisDirect") {
    return "Pilot is speaking directly to you (Jarvis). This is a casual interaction, not a radio call.";
  }
  if (ctx.recipient_type === "Ics") {
    return "Pilot is on the intercom (ICS). This is internal crew communication, not an external radio call.";
  }
  if (ctx.recipient_type === "ReservedMp") {
    return "Pilot is on a multiplayer channel. Do not respond as this is reserved for player-to-player communication.";
  }
  const radio = ctx.radio_name ?? "unknown radio";
  const freq = ctx.frequency_mhz != null ? `${ctx.frequency_mhz} MHz` : "unknown frequency";
  const rcptLabel = ctx.recipient ?? "an unknown station";
  return `Pilot is transmitting on ${ctx.channel} (${radio} ${freq}) to ${rcptLabel}. Respond as if you are handling this radio communication.`;
};

let currentSessionId: number | null = null;
let currentPttStartMs: number | null = null;

export const startAudioServer = (options: AudioServerOptions): void => {
  const { port } = options;
  const server = new WebSocketServer({ port });

  server.on("connection", (socket) => {
    let currentChannel: PttChannelContext | null = null;

    socket.on("message", (data) => {
      if (typeof data === "string") {
        handleTextMessage(data, options, (ch) => { currentChannel = ch; });
        return;
      }

      const buf = Buffer.isBuffer(data) ? data : Buffer.from(data as ArrayBuffer);

      if (isJsonBuffer(buf)) {
        handleTextMessage(buf.toString(), options, (ch) => { currentChannel = ch; });
        return;
      }

      const decoded = decodeBinaryAudioFrame(buf);
      if (!decoded || decoded.msgType !== MSG_TYPE_AUDIO_CAPTURE) {
        return;
      }

      console.debug(`[Audio] Received ${decoded.payload.length / 2} samples (binary)`);

      if (options.onAudio) {
        options.onAudio(decoded.payload, currentChannel, decoded.isFinal);
      }
    });
  });

  console.log(`Audio WS server listening on :${port}`);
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
  } catch {
    return;
  }

  if (payload && typeof payload === "object" && (payload as { type?: string }).type === "ptt_start") {
    const pttMsg = payload as {
      ptt_channel?: PttChannelContext;
      session_id?: number;
      ptt_start_ms?: number;
    };
    const channel = pttMsg.ptt_channel ?? null;
    currentSessionId = pttMsg.session_id ?? null;
    currentPttStartMs = pttMsg.ptt_start_ms ?? null;
    setChannel(channel);
    const latencyMs = Date.now() - (currentPttStartMs ?? Date.now());
    console.log(
      `[Audio:sid=${currentSessionId}] PTT start received (Δ=${latencyMs}ms from PTT press)`,
    );
    if (channel) {
      console.log(formatChannelLog(channel));
    }
    return;
  }

  if (!isAudioMessage(payload)) {
    return;
  }

  if (payload.ptt_channel) {
    console.debug(formatChannelLog(payload.ptt_channel));
  }
  console.debug(`[Audio] Received ${payload.audio_chunk.length} samples`);

  if (options.onAudio) {
    const pcm16 = new Int16Array(payload.audio_chunk);
    const buf = Buffer.from(pcm16.buffer, pcm16.byteOffset, pcm16.byteLength);
    options.onAudio(buf, payload.ptt_channel, payload.is_last ?? false);
  }
}

export function getSessionContext(): { sessionId: number | null; pttStartMs: number | null } {
  return { sessionId: currentSessionId, pttStartMs: currentPttStartMs };
}

import { WebSocketServer } from "ws";

type AudioServerOptions = {
  port: number;
  onAudio?: (audioChunk: number[], channel: PttChannelContext | null, isLast: boolean) => void;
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

export const startAudioServer = (options: AudioServerOptions): void => {
  const { port } = options;
  const server = new WebSocketServer({ port });

  server.on("connection", (socket) => {
    socket.on("message", (data) => {
      let payload: unknown;

      try {
        payload = JSON.parse(data.toString());
      } catch {
        return;
      }

      if (!isAudioMessage(payload)) {
        return;
      }

      if (payload.ptt_channel) {
         console.log(formatChannelLog(payload.ptt_channel));
       }
       console.log(`[Audio] Received ${payload.audio_chunk.length} samples`);

       if (options.onAudio) {
         options.onAudio(payload.audio_chunk, payload.ptt_channel, payload.is_last ?? false);
       }
    });
  });

  console.log(`Audio WS server listening on :${port}`);
};

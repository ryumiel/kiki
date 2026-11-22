export const MSG_TYPE_AUDIO_DATA = 0x01;
export const MSG_TYPE_AUDIO_CAPTURE = 0x02;

const HEADER_SIZE = 6;

export interface BinaryAudioFrame {
  msgType: number;
  sampleRate: number;
  isFinal: boolean;
  payload: Buffer;
}

export function encodeBinaryAudioFrame(
  msgType: number,
  sampleRate: number,
  isFinal: boolean,
  pcm16Buffer: Buffer,
): Buffer {
  const buf = Buffer.allocUnsafe(HEADER_SIZE + pcm16Buffer.length);
  buf[0] = msgType;
  buf.writeUInt32LE(sampleRate, 1);
  buf[5] = isFinal ? 0x01 : 0x00;
  pcm16Buffer.copy(buf, HEADER_SIZE);
  return buf;
}

export function decodeBinaryAudioFrame(
  buffer: Buffer,
): BinaryAudioFrame | null {
  if (buffer.length < HEADER_SIZE) {
    return null;
  }

  const msgType = buffer[0];
  const sampleRate = buffer.readUInt32LE(1);
  const flags = buffer[5];
  const isFinal = (flags & 0x01) !== 0;
  const payload = buffer.subarray(HEADER_SIZE);

  return { msgType, sampleRate, isFinal, payload };
}

export const MSG_TYPE_OWNED_AUDIO = 3;
export const OWNED_AUDIO_VERSION = 1;
export const OWNED_AUDIO_MAX_SIZE = 256 * 1024;
const OWNED_HEADER_SIZE = 23;
export interface OwnedAudioFrame {
  operation: number;
  outputSeq: number;
  sourceOffset: number;
  sampleRate: number;
  payload: Buffer;
}
export class OwnedAudioError extends Error {}
function validateOwned(f: OwnedAudioFrame): void {
  if (f.payload.length > OWNED_AUDIO_MAX_SIZE - OWNED_HEADER_SIZE)
    throw new OwnedAudioError("size");
  if (!Number.isSafeInteger(f.outputSeq) || f.outputSeq < 1)
    throw new OwnedAudioError("sequence");
  if (!Number.isSafeInteger(f.sourceOffset) || f.sourceOffset < 0)
    throw new OwnedAudioError("offset");
  let valid: boolean;
  switch (f.operation) {
    case 1:
      valid =
        f.sourceOffset === 0 &&
        f.sampleRate === 24000 &&
        f.payload.length === 0;
      break;
    case 2:
      valid =
        f.sampleRate === 24000 &&
        f.payload.length > 0 &&
        f.payload.length % 2 === 0;
      break;
    case 3:
      valid = f.sampleRate === 24000 && f.payload.length === 0;
      break;
    case 4:
      valid =
        f.sourceOffset === 0 && f.sampleRate === 0 && f.payload.length === 0;
      break;
    case 5:
      valid =
        f.sourceOffset === 0 &&
        f.sampleRate === 0 &&
        f.payload.length === 1 &&
        (f.payload[0] === 1 || f.payload[0] === 2);
      break;
    default:
      throw new OwnedAudioError("operation");
  }
  if (!valid) throw new OwnedAudioError("shape");
}
export function encodeOwnedAudioFrame(f: OwnedAudioFrame): Buffer {
  validateOwned(f);
  const b = Buffer.alloc(OWNED_HEADER_SIZE + f.payload.length);
  b[0] = MSG_TYPE_OWNED_AUDIO;
  b[1] = OWNED_AUDIO_VERSION;
  b[2] = f.operation;
  b.writeBigUInt64LE(BigInt(f.outputSeq), 3);
  b.writeBigUInt64LE(BigInt(f.sourceOffset), 11);
  b.writeUInt32LE(f.sampleRate, 19);
  f.payload.copy(b, OWNED_HEADER_SIZE);
  return b;
}
export function decodeOwnedAudioFrame(b: Buffer): OwnedAudioFrame {
  if (b.length > OWNED_AUDIO_MAX_SIZE) throw new OwnedAudioError("size");
  if (b.length < OWNED_HEADER_SIZE || b[0] !== MSG_TYPE_OWNED_AUDIO)
    throw new OwnedAudioError("header");
  if (b[1] !== OWNED_AUDIO_VERSION) throw new OwnedAudioError("version");
  const f = {
    operation: b[2],
    outputSeq: Number(b.readBigUInt64LE(3)),
    sourceOffset: Number(b.readBigUInt64LE(11)),
    sampleRate: b.readUInt32LE(19),
    payload: Buffer.from(b.subarray(23)),
  };
  validateOwned(f);
  return f;
}

export type AudioEnvelope =
  | {
      type: "handshake";
      version: string;
      role: "rio_audio";
      auth_token?: string;
      audio_output_version: 1;
    }
  | { type: "audio_ready"; version: 1; connection_id: string }
  | {
      type: "audio_final_received";
      version: 1;
      connection_id: string;
      output_seq: number;
      source_samples: number;
    }
  | {
      type: "audio_terminal";
      version: 1;
      connection_id: string;
      output_seq: number;
      source_samples: number;
      outcome: "drained" | "aborted";
      reason: string;
      playback_checkpoint_source_samples?: number;
    }
  | {
      type: "audio_ping" | "audio_pong";
      version: 1;
      connection_id: string;
      nonce: number;
    };
const abortReasons = [
  "interrupted",
  "incomplete",
  "transport_lost",
  "device_reset",
  "device_stalled",
  "delivery_timeout",
  "protocol_error",
  "shutdown",
];
export function parseAudioEnvelope(text: string): AudioEnvelope {
  if (Buffer.byteLength(text) > OWNED_AUDIO_MAX_SIZE)
    throw new OwnedAudioError("size");
  let v: unknown;
  try {
    v = JSON.parse(text);
  } catch {
    throw new OwnedAudioError("json");
  }
  if (!v || typeof v !== "object" || Array.isArray(v))
    throw new OwnedAudioError("envelope");
  const o = v as Record<string, unknown>;
  const keys = (names: string[]) =>
    Object.keys(o).length === names.length &&
    names.every((k) => Object.hasOwn(o, k));
  const positive = (n: unknown) =>
    typeof n === "number" && Number.isSafeInteger(n) && n > 0;
  const count = (n: unknown) =>
    typeof n === "number" && Number.isSafeInteger(n) && n >= 0;
  if (o.type === "handshake") {
    if (
      (keys(["type", "version", "role", "audio_output_version"]) ||
        keys([
          "type",
          "version",
          "role",
          "auth_token",
          "audio_output_version",
        ])) &&
      typeof o.version === "string" &&
      o.version.length > 0 &&
      o.role === "rio_audio" &&
      (o.auth_token === undefined ||
        (typeof o.auth_token === "string" && o.auth_token.length > 0)) &&
      o.audio_output_version === 1
    )
      return o as AudioEnvelope;
    throw new OwnedAudioError("envelope");
  }
  if (
    o.version !== 1 ||
    typeof o.connection_id !== "string" ||
    !/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(
      o.connection_id,
    )
  )
    throw new OwnedAudioError("envelope");
  const common = ["type", "version", "connection_id"];
  let valid = false;
  switch (o.type) {
    case "audio_ready":
      valid = keys(common);
      break;
    case "audio_ping":
    case "audio_pong":
      valid = keys([...common, "nonce"]) && positive(o.nonce);
      break;
    case "audio_final_received":
      valid =
        keys([...common, "output_seq", "source_samples"]) &&
        positive(o.output_seq) &&
        count(o.source_samples);
      break;
    case "audio_terminal":
      valid =
        (keys([
          ...common,
          "output_seq",
          "source_samples",
          "outcome",
          "reason",
        ]) ||
          (keys([
            ...common,
            "output_seq",
            "source_samples",
            "outcome",
            "reason",
            "playback_checkpoint_source_samples",
          ]) &&
            count(o.playback_checkpoint_source_samples))) &&
        positive(o.output_seq) &&
        count(o.source_samples) &&
        ((o.outcome === "drained" && o.reason === "completed") ||
          (o.outcome === "aborted" &&
            typeof o.reason === "string" &&
            abortReasons.includes(o.reason)));
      break;
  }
  if (!valid) throw new OwnedAudioError("envelope");
  return o as AudioEnvelope;
}
export function encodeAudioEnvelope(envelope: AudioEnvelope): string {
  const text = JSON.stringify(envelope);
  parseAudioEnvelope(text);
  return text;
}

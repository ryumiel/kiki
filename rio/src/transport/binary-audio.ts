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

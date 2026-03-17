import { describe, expect, it } from "vitest";
import {
  decodeBinaryAudioFrame,
  encodeBinaryAudioFrame,
  MSG_TYPE_AUDIO_CAPTURE,
  MSG_TYPE_AUDIO_DATA,
} from "./binary-audio";

function expectFrame<T>(frame: T | null): T {
  expect(frame).not.toBeNull();
  if (frame === null) {
    throw new Error("Expected frame to be decoded");
  }
  return frame;
}

describe("Binary Audio Frame Protocol", () => {
  it("encodes audio_data frame correctly", () => {
    // PCM16 LE: i16 min (-32768) = [0x00, 0x80], i16 max (32767) = [0xFF, 0x7F]
    const pcm16 = Buffer.from([0x00, 0x80, 0xff, 0x7f]);

    const encoded = encodeBinaryAudioFrame(
      MSG_TYPE_AUDIO_DATA,
      24000,
      false,
      pcm16,
    );

    expect(encoded.length).toBe(10);
    expect(encoded[0]).toBe(0x01); // msg_type
    expect(encoded.readUInt32LE(1)).toBe(24000); // sample_rate LE
    expect(encoded[5]).toBe(0x00); // flags: not final
    expect(Buffer.compare(encoded.subarray(6), pcm16)).toBe(0);
  });

  it("decodes audio_data frame correctly", () => {
    const buffer = Buffer.from([
      0x01, // msg_type = audio_data
      0xc0,
      0x5d,
      0x00,
      0x00, // sample_rate = 24000 LE
      0x00, // flags = not final
      0x00,
      0x80,
      0xff,
      0x7f, // payload
    ]);

    const frame = expectFrame(decodeBinaryAudioFrame(buffer));

    expect(frame.msgType).toBe(MSG_TYPE_AUDIO_DATA);
    expect(frame.sampleRate).toBe(24000);
    expect(frame.isFinal).toBe(false);
    expect(
      Buffer.compare(frame.payload, Buffer.from([0x00, 0x80, 0xff, 0x7f])),
    ).toBe(0);
  });

  it("handles is_final with empty payload", () => {
    const buffer = Buffer.from([
      0x01, // msg_type
      0xc0,
      0x5d,
      0x00,
      0x00, // sample_rate = 24000 LE
      0x01, // flags = is_final
      // no payload
    ]);

    const frame = expectFrame(decodeBinaryAudioFrame(buffer));

    expect(frame.isFinal).toBe(true);
    expect(frame.payload.length).toBe(0);
  });

  it("rejects too-short buffer", () => {
    const buffer = Buffer.from([0x01, 0xc0, 0x5d, 0x00, 0x00]);

    const frame = decodeBinaryAudioFrame(buffer);

    expect(frame).toBeNull();
  });

  it("encodes audio_capture frame with is_final", () => {
    const pcm16 = Buffer.from([0x10, 0x20, 0x30, 0x40]);

    const encoded = encodeBinaryAudioFrame(
      MSG_TYPE_AUDIO_CAPTURE,
      24000,
      true,
      pcm16,
    );

    expect(encoded[0]).toBe(0x02); // msg_type = audio_capture
    expect(encoded[5]).toBe(0x01); // flags: is_final
    expect(Buffer.compare(encoded.subarray(6), pcm16)).toBe(0);
  });

  it("roundtrips encode/decode with i16 min/max", () => {
    const pcm16 = Buffer.alloc(4);
    pcm16.writeInt16LE(-32768, 0); // i16::MIN
    pcm16.writeInt16LE(32767, 2); // i16::MAX

    const encoded = encodeBinaryAudioFrame(
      MSG_TYPE_AUDIO_DATA,
      24000,
      false,
      pcm16,
    );
    const decoded = expectFrame(decodeBinaryAudioFrame(encoded));

    expect(decoded.payload.readInt16LE(0)).toBe(-32768);
    expect(decoded.payload.readInt16LE(2)).toBe(32767);
  });

  it("binary audio round-trip preserves exact PCM16 data", () => {
    const pcm16 = Buffer.from(new Int16Array([32767, -32768, 0]).buffer);

    const encoded = encodeBinaryAudioFrame(
      MSG_TYPE_AUDIO_DATA,
      24000,
      false,
      pcm16,
    );
    const decoded = expectFrame(decodeBinaryAudioFrame(encoded));

    expect(decoded.payload.equals(pcm16)).toBe(true);
    expect(decoded.msgType).toBe(MSG_TYPE_AUDIO_DATA);
    expect(decoded.sampleRate).toBe(24000);
    expect(decoded.isFinal).toBe(false);
  });
});

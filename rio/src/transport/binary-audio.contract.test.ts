import { readFileSync } from "node:fs";
import { join } from "node:path";
import Ajv2020 from "ajv/dist/2020";
import { describe, expect, it } from "vitest";
import type { FallbackAudioMessage } from "./audio-ws";
import {
  decodeBinaryAudioFrame,
  encodeBinaryAudioFrame,
  MSG_TYPE_AUDIO_CAPTURE,
} from "./binary-audio";

function expectFrame<T>(frame: T | null): T {
  expect(frame).not.toBeNull();
  if (frame === null) {
    throw new Error("Expected frame to be decoded");
  }
  return frame;
}

// Fixtures live at contracts/fixtures/ relative to workspace root.
// __dirname = agent-service/src/transport/ → go up 3 levels to reach workspace root,
// then into contracts/fixtures/
const fixturesDir = join(__dirname, "../../../contracts/fixtures");
const contractsDir = join(__dirname, "../../../contracts");

interface FixtureExpected {
  msgType: number;
  sampleRate: number;
  isFinal: boolean;
  payloadLength: number;
  samples: number[];
}

interface FixtureEntry {
  file: string;
  description: string;
  expected: FixtureExpected;
}

interface Manifest {
  dispatch_safe_first_bytes_must_not_be: number[];
  fixtures: FixtureEntry[];
}

const manifest: Manifest = JSON.parse(
  readFileSync(join(fixturesDir, "manifest.json"), "utf8"),
);

describe("Binary Audio Wire Contract Tests", () => {
  // --- dispatch safety ---
  it("MSG_TYPE_AUDIO_CAPTURE is not misrouted by isJsonBuffer()", () => {
    // 0x7B = '{', 0x5B = '[' — the TS receiver routes those first bytes to the JSON parser
    expect(MSG_TYPE_AUDIO_CAPTURE).not.toBe(0x7b); // 0x7B = '{', would be misrouted by isJsonBuffer()
    expect(MSG_TYPE_AUDIO_CAPTURE).not.toBe(0x5b); // 0x5B = '[', would be misrouted by isJsonBuffer()
  });

  it("manifest dispatch_safe_first_bytes_must_not_be matches constants", () => {
    for (const forbidden of manifest.dispatch_safe_first_bytes_must_not_be) {
      expect(MSG_TYPE_AUDIO_CAPTURE).not.toBe(forbidden);
    }
  });

  // --- manifest-driven: decode all fixtures ---
  describe("manifest-driven fixture validation", () => {
    for (const fixture of manifest.fixtures) {
      it(`decodes ${fixture.file}: ${fixture.description}`, () => {
        const bytes = readFileSync(join(fixturesDir, fixture.file));
        const frame = expectFrame(decodeBinaryAudioFrame(bytes));

        expect(frame.msgType).toBe(fixture.expected.msgType);
        expect(frame.sampleRate).toBe(fixture.expected.sampleRate);
        expect(frame.isFinal).toBe(fixture.expected.isFinal);
        expect(frame.payload.length).toBe(fixture.expected.payloadLength);

        // Verify sample values
        for (let i = 0; i < fixture.expected.samples.length; i++) {
          expect(frame.payload.readInt16LE(i * 2)).toBe(
            fixture.expected.samples[i],
          );
        }
      });
    }
  });

  // --- manifest-driven: re-encode roundtrip for all fixtures ---
  describe("encode roundtrip matches committed fixture bytes", () => {
    for (const fixture of manifest.fixtures) {
      it(`re-encodes ${fixture.file} to identical bytes`, () => {
        const committed = readFileSync(join(fixturesDir, fixture.file));
        const frame = expectFrame(decodeBinaryAudioFrame(committed));

        const reEncoded = encodeBinaryAudioFrame(
          frame.msgType,
          frame.sampleRate,
          frame.isFinal,
          frame.payload,
        );

        expect(Buffer.compare(reEncoded, committed)).toBe(0);
      });
    }
  });

  // --- focused per-fixture tests ---
  it("data-frame-4samples decodes to expected samples [i16::MIN, 0, i16::MAX, 42]", () => {
    const bytes = readFileSync(join(fixturesDir, "data-frame-4samples.bin"));
    const frame = expectFrame(decodeBinaryAudioFrame(bytes));

    expect(frame.msgType).toBe(MSG_TYPE_AUDIO_CAPTURE);
    expect(frame.sampleRate).toBe(24000);
    expect(frame.isFinal).toBe(false);
    expect(frame.payload.length).toBe(8); // 4 samples × 2 bytes

    expect(frame.payload.readInt16LE(0)).toBe(-32768); // i16::MIN
    expect(frame.payload.readInt16LE(2)).toBe(0);
    expect(frame.payload.readInt16LE(4)).toBe(32767); // i16::MAX
    expect(frame.payload.readInt16LE(6)).toBe(42);
  });

  it("sentinel frame decodes with isFinal=true and empty payload", () => {
    const bytes = readFileSync(join(fixturesDir, "sentinel-frame.bin"));
    const frame = expectFrame(decodeBinaryAudioFrame(bytes));

    expect(frame.msgType).toBe(MSG_TYPE_AUDIO_CAPTURE);
    expect(frame.sampleRate).toBe(24000);
    expect(frame.isFinal).toBe(true);
    expect(frame.payload.length).toBe(0);
  });

  it("empty payload frame decodes correctly", () => {
    const bytes = readFileSync(join(fixturesDir, "data-frame-empty.bin"));
    const frame = expectFrame(decodeBinaryAudioFrame(bytes));

    expect(frame.msgType).toBe(MSG_TYPE_AUDIO_CAPTURE);
    expect(frame.sampleRate).toBe(24000);
    expect(frame.isFinal).toBe(false);
    expect(frame.payload.length).toBe(0);
  });

  it("single sample frame decodes correctly", () => {
    const bytes = readFileSync(
      join(fixturesDir, "data-frame-single-sample.bin"),
    );
    const frame = expectFrame(decodeBinaryAudioFrame(bytes));

    expect(frame.msgType).toBe(MSG_TYPE_AUDIO_CAPTURE);
    expect(frame.sampleRate).toBe(24000);
    expect(frame.isFinal).toBe(false);
    expect(frame.payload.length).toBe(2); // 1 sample × 2 bytes
    expect(frame.payload.readInt16LE(0)).toBe(12345);
  });

  // --- metadata JSON ---
  it("metadata JSON matches schema and expected fields", () => {
    const metadataPath = join(fixturesDir, "fallback-metadata.json");
    const schemaPath = join(contractsDir, "fallback-audio.schema.json");

    const metadata: FallbackAudioMessage = JSON.parse(
      readFileSync(metadataPath, "utf8"),
    );
    const schema = JSON.parse(readFileSync(schemaPath, "utf8"));

    const ajv = new Ajv2020({ allErrors: true });
    const validate = ajv.compile(schema);
    const valid = validate(metadata);

    if (!valid) {
      const errors = validate.errors
        ?.map((e) => `${e.instancePath} ${e.message}`)
        .join("\n");
      throw new Error(
        `fallback-metadata.json failed schema validation:\n${errors}`,
      );
    }

    expect(metadata.type).toBe("fallback_audio");
    expect(typeof metadata.session_id).toBe("string");
    expect(metadata.session_id.length).toBeGreaterThan(0);
    expect(typeof metadata.recipient_class).toBe("string");
    expect(metadata.recipient_class.length).toBeGreaterThan(0);
  });
});

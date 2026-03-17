/**
 * Audio Pipeline E2E Test
 *
 * Validates the end-to-end audio feedback pipeline:
 * - WAV file → PCM16 chunks → Audio WS → xAI client
 * - Verifies: append events, commit event, response.create event
 * - Verifies: session.update called once (not per chunk)
 */

import { readFileSync } from "fs";
import { join } from "path";
import { afterAll, beforeAll, describe, expect, test, vi } from "vitest";
import WebSocket from "ws";
import type { PttChannelContext } from "../../src/transport/audio-ws";
import { skipIfAudioPipelineUnavailable } from "./utils/preflight";

const WAV_FILE_PATH = join(__dirname, "../../test-data/ready_to_takeoff.wav");
const AUDIO_WS_URL = "ws://localhost:8080/audio";
const CHUNK_SIZE = 480; // 480 samples per chunk (20ms at 24kHz)

interface XaiEvent {
  type: string;
  [key: string]: unknown;
}

function parseWavFile(buffer: Buffer): Int16Array {
  const dataStart = 44;
  const pcmData = buffer.slice(dataStart);
  return new Int16Array(pcmData.buffer, pcmData.byteOffset, pcmData.length / 2);
}

function chunkSamples(samples: Int16Array, chunkSize: number): Int16Array[] {
  const chunks: Int16Array[] = [];
  for (let i = 0; i < samples.length; i += chunkSize) {
    chunks.push(samples.slice(i, Math.min(i + chunkSize, samples.length)));
  }
  return chunks;
}

function createAudioMessage(
  samples: Int16Array,
  isLast: boolean,
  channel: PttChannelContext | null = null,
): { audio: number[]; ptt_channel: PttChannelContext; is_last: boolean } {
  return {
    audio: Array.from(samples),
    ptt_channel: channel || {
      channel: "TX4",
      radio_name: null,
      frequency_mhz: null,
      recipient: null,
      recipient_type: "SystemAgent",
      recipient_category: null,
    },
    is_last: isLast,
  };
}

skipIfAudioPipelineUnavailable()(
  "Audio pipeline: WAV file → xAI events",
  () => {
    test("streams audio chunks and produces correct xAI event sequence", async () => {
      const wavBuffer = readFileSync(WAV_FILE_PATH);
      const samples = parseWavFile(wavBuffer);
      const chunks = chunkSamples(samples, CHUNK_SIZE);

      console.log(
        `[audio-pipeline] Loaded WAV: ${samples.length} samples, ${chunks.length} chunks`,
      );

      const xaiEvents: XaiEvent[] = [];
      const originalSend = WebSocket.prototype.send;

      const sendSpy = vi
        .spyOn(WebSocket.prototype, "send")
        .mockImplementation(function (this: WebSocket, data: unknown) {
          if (typeof data === "string") {
            try {
              const event = JSON.parse(data) as XaiEvent;
              if (
                event.type?.startsWith("input_audio_buffer") ||
                event.type === "response.create" ||
                event.type === "session.update"
              ) {
                xaiEvents.push(event);
                console.log(`[xAI Event] ${event.type}`);
              }
            } catch {
              // non-JSON
            }
          }
          return originalSend.call(this, data);
        });

      const ws = new WebSocket(AUDIO_WS_URL);

      await new Promise<void>((resolve, reject) => {
        ws.on("open", resolve);
        ws.on("error", reject);
        setTimeout(() => reject(new Error("Connection timeout")), 5000);
      });

      console.log("[audio-pipeline] Connected to audio WS");

      for (let i = 0; i < chunks.length; i++) {
        const isLast = i === chunks.length - 1;
        ws.send(JSON.stringify(createAudioMessage(chunks[i], isLast)));
        await new Promise((resolve) => setTimeout(resolve, 20));
      }

      console.log(`[audio-pipeline] Sent ${chunks.length} chunks`);

      await new Promise((resolve) => setTimeout(resolve, 2000));

      ws.close();
      sendSpy.mockRestore();

      const appendEvents = xaiEvents.filter(
        (e) => e.type === "input_audio_buffer.append",
      );
      const commitEvents = xaiEvents.filter(
        (e) => e.type === "input_audio_buffer.commit",
      );
      const responseCreateEvents = xaiEvents.filter(
        (e) => e.type === "response.create",
      );
      const sessionUpdateEvents = xaiEvents.filter(
        (e) => e.type === "session.update",
      );

      console.log(
        `[audio-pipeline] Events captured: append=${appendEvents.length}, commit=${commitEvents.length}, response.create=${responseCreateEvents.length}, session.update=${sessionUpdateEvents.length}`,
      );

      expect(appendEvents.length).toBeGreaterThan(0);
      expect(appendEvents.length).toBe(chunks.length);
      expect(commitEvents.length).toBe(1);
      expect(responseCreateEvents.length).toBe(1);
      expect(sessionUpdateEvents.length).toBeLessThanOrEqual(1);
    }, 30_000);
  },
);

test("Audio pipeline: Mock validation (no xAI key required)", () => {
  // Load WAV file
  const wavBuffer = readFileSync(WAV_FILE_PATH);
  const samples = parseWavFile(wavBuffer);
  const chunks = chunkSamples(samples, CHUNK_SIZE);

  // Verify WAV parsing
  expect(samples.length).toBeGreaterThan(0);
  expect(chunks.length).toBeGreaterThan(0);

  // Verify chunk size
  for (let i = 0; i < chunks.length - 1; i++) {
    expect(chunks[i].length).toBe(CHUNK_SIZE);
  }

  // Verify last chunk may be smaller
  expect(chunks[chunks.length - 1].length).toBeLessThanOrEqual(CHUNK_SIZE);

  // Verify AudioMessage format
  const message = createAudioMessage(chunks[0], false);
  expect(message.audio).toHaveLength(CHUNK_SIZE);
  expect(message.is_last).toBe(false);
  expect(message.ptt_channel?.recipient_type).toBe("SystemAgent");

  const finalMessage = createAudioMessage(chunks[chunks.length - 1], true);
  expect(finalMessage.is_last).toBe(true);

  console.log(
    `[audio-pipeline] Mock validation passed: ${samples.length} samples, ${chunks.length} chunks`,
  );
});

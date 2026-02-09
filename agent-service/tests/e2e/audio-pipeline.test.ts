/**
 * Audio Pipeline E2E Test
 *
 * Validates the end-to-end audio feedback pipeline:
 * - WAV file → PCM16 chunks → Audio WS → xAI client
 * - Verifies: append events, commit event, response.create event
 * - Verifies: session.update called once (not per chunk)
 */
import { expect, test, vi, beforeAll, afterAll } from "vitest";
import { readFileSync } from "fs";
import { join } from "path";
import WebSocket from "ws";
import type { PttChannelContext } from "../../src/transport/audio-ws";

const WAV_FILE_PATH = join(__dirname, "../../test-data/ready_to_takeoff.wav");
const AUDIO_WS_URL = "ws://localhost:8080/audio";
const CHUNK_SIZE = 480; // 480 samples per chunk (20ms at 24kHz)

interface XaiEvent {
  type: string;
  [key: string]: unknown;
}

/**
 * Parse WAV file and extract PCM16 samples
 */
function parseWavFile(buffer: Buffer): Int16Array {
  // WAV format: 44-byte header, then raw PCM16 LE data
  // We skip header validation for simplicity (assume valid WAV)
  const dataStart = 44;
  const pcmData = buffer.slice(dataStart);
  
  // Convert to Int16Array (PCM16 LE)
  const samples = new Int16Array(
    pcmData.buffer,
    pcmData.byteOffset,
    pcmData.length / 2
  );
  
  return samples;
}

/**
 * Split PCM16 samples into chunks
 */
function chunkSamples(samples: Int16Array, chunkSize: number): Int16Array[] {
  const chunks: Int16Array[] = [];
  for (let i = 0; i < samples.length; i += chunkSize) {
    const chunk = samples.slice(i, Math.min(i + chunkSize, samples.length));
    chunks.push(chunk);
  }
  return chunks;
}

/**
 * Create AudioMessage JSON payload
 */
function createAudioMessage(
  samples: Int16Array,
  isLast: boolean,
  channel: PttChannelContext | null = null
): { audio: number[]; ptt_channel: PttChannelContext; is_last: boolean } {
  return {
    audio: Array.from(samples),
    ptt_channel: channel || {
      channel: "JarvisDirect",
      radio_name: null,
      frequency_mhz: null,
      recipient: null,
      recipient_type: "JarvisDirect",
    },
    is_last: isLast,
  };
}

test.skipIf(!process.env.XAI_API_KEY)(
  "Audio pipeline: WAV file → xAI events",
  async () => {
    // Load WAV file
    const wavBuffer = readFileSync(WAV_FILE_PATH);
    const samples = parseWavFile(wavBuffer);
    const chunks = chunkSamples(samples, CHUNK_SIZE);
    
    console.log(`[audio-pipeline] Loaded WAV: ${samples.length} samples, ${chunks.length} chunks`);
    
    // Track xAI events (mock or spy)
    const xaiEvents: XaiEvent[] = [];
    const originalSend = WebSocket.prototype.send;
    
    // Spy on WebSocket.send to capture xAI events
    const sendSpy = vi.spyOn(WebSocket.prototype, "send").mockImplementation(function (this: WebSocket, data: unknown) {
      if (typeof data === "string") {
        try {
          const event = JSON.parse(data) as XaiEvent;
          if (event.type?.startsWith("input_audio_buffer") || event.type === "response.create" || event.type === "session.update") {
            xaiEvents.push(event);
            console.log(`[xAI Event] ${event.type}`);
          }
        } catch {
          // Ignore non-JSON messages
        }
      }
      // Call original send for actual transmission
      return originalSend.call(this, data);
    });
    
    // Connect to audio WS
    const ws = new WebSocket(AUDIO_WS_URL);
    
    await new Promise<void>((resolve, reject) => {
      ws.on("open", resolve);
      ws.on("error", reject);
      setTimeout(() => reject(new Error("Connection timeout")), 5000);
    });
    
    console.log("[audio-pipeline] Connected to audio WS");
    
    // Send audio chunks
    for (let i = 0; i < chunks.length; i++) {
      const isLast = i === chunks.length - 1;
      const message = createAudioMessage(chunks[i], isLast);
      ws.send(JSON.stringify(message));
      
      // Small delay between chunks (simulate real-time streaming)
      await new Promise((resolve) => setTimeout(resolve, 20));
    }
    
    console.log(`[audio-pipeline] Sent ${chunks.length} chunks`);
    
    // Wait for xAI events to be captured
    await new Promise((resolve) => setTimeout(resolve, 2000));
    
    // Close connection
    ws.close();
    sendSpy.mockRestore();
    
    // Assertions
    const appendEvents = xaiEvents.filter((e) => e.type === "input_audio_buffer.append");
    const commitEvents = xaiEvents.filter((e) => e.type === "input_audio_buffer.commit");
    const responseCreateEvents = xaiEvents.filter((e) => e.type === "response.create");
    const sessionUpdateEvents = xaiEvents.filter((e) => e.type === "session.update");
    
    console.log(`[audio-pipeline] Events captured: append=${appendEvents.length}, commit=${commitEvents.length}, response.create=${responseCreateEvents.length}, session.update=${sessionUpdateEvents.length}`);
    
    // Verify: append events sent for each chunk
    expect(appendEvents.length).toBeGreaterThan(0);
    expect(appendEvents.length).toBe(chunks.length);
    
    // Verify: commit sent exactly once
    expect(commitEvents.length).toBe(1);
    
    // Verify: response.create sent exactly once
    expect(responseCreateEvents.length).toBe(1);
    
    // Verify: session.update sent at most once (not per chunk)
    expect(sessionUpdateEvents.length).toBeLessThanOrEqual(1);
  },
  30000 // 30s timeout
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
  expect(message.ptt_channel?.recipient_type).toBe("JarvisDirect");
  
  const finalMessage = createAudioMessage(chunks[chunks.length - 1], true);
  expect(finalMessage.is_last).toBe(true);
  
  console.log(`[audio-pipeline] Mock validation passed: ${samples.length} samples, ${chunks.length} chunks`);
});

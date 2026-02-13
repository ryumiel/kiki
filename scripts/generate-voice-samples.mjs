#!/usr/bin/env node

/**
 * Voice Sample Generator for Jarvis
 * 
 * Connects to xAI Realtime API and generates voice samples for all 5 voices.
 * Saves as WAV files (PCM16 LE, 24kHz, mono) to launcher/src/assets/voices/
 * 
 * Usage: XAI_API_KEY=sk-... node scripts/generate-voice-samples.mjs
 * 
 * Prerequisites:
 *   npm install ws
 * Or run from agent-service where ws is already installed:
 *   cd agent-service && npm install
 */

import fs from 'fs';
import path from 'path';
import { fileURLToPath } from 'url';
import { WebSocket } from 'ws';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const PROJECT_ROOT = path.resolve(__dirname, '..');
const VOICES_DIR = path.join(PROJECT_ROOT, 'launcher', 'src', 'assets', 'voices');

const VOICES = ['Ara', 'Eve', 'Leo', 'Rex', 'Sal'];
const XAI_API_KEY = process.env.XAI_API_KEY;
const TEST_TEXT = 'Jarvis online. Ready for your command, pilot.';

// WAV format constants
const SAMPLE_RATE = 24000;
const CHANNELS = 1;
const BITS_PER_SAMPLE = 16;
const BYTES_PER_SAMPLE = BITS_PER_SAMPLE / 8;

if (!XAI_API_KEY) {
  console.error('ERROR: XAI_API_KEY environment variable not set');
  process.exit(1);
}

/**
 * Write WAV header for PCM16 LE audio
 * @param {Buffer} pcmData - Raw PCM16 LE audio data
 * @returns {Buffer} Complete WAV file
 */
function createWavFile(pcmData) {
  const dataSize = pcmData.length;
  const fileSize = 36 + dataSize;
  
  const buffer = Buffer.alloc(44 + dataSize);
  let offset = 0;

  // RIFF header
  buffer.write('RIFF', offset); offset += 4;
  buffer.writeUInt32LE(fileSize, offset); offset += 4;
  buffer.write('WAVE', offset); offset += 4;

  // fmt subchunk
  buffer.write('fmt ', offset); offset += 4;
  buffer.writeUInt32LE(16, offset); offset += 4; // Subchunk1Size (16 for PCM)
  buffer.writeUInt16LE(1, offset); offset += 2;  // AudioFormat (1 = PCM)
  buffer.writeUInt16LE(CHANNELS, offset); offset += 2;
  buffer.writeUInt32LE(SAMPLE_RATE, offset); offset += 4;
  buffer.writeUInt32LE(SAMPLE_RATE * CHANNELS * BYTES_PER_SAMPLE, offset); offset += 4; // ByteRate
  buffer.writeUInt16LE(CHANNELS * BYTES_PER_SAMPLE, offset); offset += 2; // BlockAlign
  buffer.writeUInt16LE(BITS_PER_SAMPLE, offset); offset += 2;

  // data subchunk
  buffer.write('data', offset); offset += 4;
  buffer.writeUInt32LE(dataSize, offset); offset += 4;

  // Copy PCM data
  pcmData.copy(buffer, offset);

  return buffer;
}

/**
 * Connect to xAI Realtime API and generate voice sample
 * @param {string} voice - Voice name (Ara, Eve, Leo, Rex, Sal)
 * @returns {Promise<Buffer>} PCM16 audio data
 */
function generateVoiceSample(voice) {
  return new Promise((resolve, reject) => {
    const ws = new WebSocket('wss://api.x.ai/v1/realtime', {
      headers: {
        'Authorization': `Bearer ${XAI_API_KEY}`,
      },
    });

    let audioChunks = [];
    let audioComplete = false;

    const timeout = setTimeout(() => {
      ws.close();
      reject(new Error(`Timeout generating voice sample for ${voice}`));
    }, 30000);

    ws.on('open', () => {
      console.log(`[${voice}] Connected to xAI Realtime API`);

      // Send session.update with voice configuration
      const sessionUpdate = {
        type: 'session.update',
        session: {
          model: 'grok-2-realtime',
          voice: voice,
          audio: {
            input: {
              format: {
                type: 'audio/pcm',
                rate: 24000,
              },
            },
            output: {
              format: {
                type: 'audio/pcm',
                rate: 24000,
              },
            },
          },
        },
      };

      ws.send(JSON.stringify(sessionUpdate));
    });

    ws.on('message', (data) => {
      try {
        const message = JSON.parse(data);

        if (message.type === 'session.created') {
          console.log(`[${voice}] Session created`);

          // Send conversation item with test text
          const itemCreate = {
            type: 'conversation.item.create',
            item: {
              type: 'message',
              role: 'user',
              content: [
                {
                  type: 'text',
                  text: TEST_TEXT,
                },
              ],
            },
          };

          ws.send(JSON.stringify(itemCreate));
        } else if (message.type === 'conversation.item.created') {
          console.log(`[${voice}] Conversation item created`);

          // Request response generation
          const responseCreate = {
            type: 'response.create',
            response: {
              modalities: ['text', 'audio'],
            },
          };

          ws.send(JSON.stringify(responseCreate));
        } else if (message.type === 'response.output_audio.delta') {
          // Collect base64 audio chunks
          if (message.delta) {
            audioChunks.push(message.delta);
          }
        } else if (message.type === 'response.done') {
          console.log(`[${voice}] Response complete, audio chunks: ${audioChunks.length}`);
          audioComplete = true;

          // Decode base64 audio chunks and combine
          const pcmData = Buffer.concat(
            audioChunks.map(chunk => Buffer.from(chunk, 'base64'))
          );

          console.log(`[${voice}] Generated ${pcmData.length} bytes of PCM audio`);

          clearTimeout(timeout);
          ws.close();
          resolve(pcmData);
        } else if (message.type === 'error') {
          console.error(`[${voice}] API Error:`, message.error);
          clearTimeout(timeout);
          ws.close();
          reject(new Error(`API error: ${message.error?.message || 'Unknown error'}`));
        }
      } catch (err) {
        console.error(`[${voice}] Parse error:`, err.message);
      }
    });

    ws.on('error', (err) => {
      console.error(`[${voice}] WebSocket error:`, err.message);
      clearTimeout(timeout);
      reject(err);
    });

    ws.on('close', () => {
      if (!audioComplete) {
        clearTimeout(timeout);
        reject(new Error(`Connection closed before audio generation completed for ${voice}`));
      }
    });
  });
}

/**
 * Main execution
 */
async function main() {
  console.log('🎙️  Jarvis Voice Sample Generator');
  console.log(`📁 Output directory: ${VOICES_DIR}`);
  console.log(`🎤 Voices: ${VOICES.join(', ')}`);
  console.log('');

  // Ensure output directory exists
  if (!fs.existsSync(VOICES_DIR)) {
    fs.mkdirSync(VOICES_DIR, { recursive: true });
    console.log(`✓ Created directory: ${VOICES_DIR}`);
  }

  const results = {
    success: [],
    failed: [],
  };

  for (const voice of VOICES) {
    try {
      console.log(`\n⏳ Generating sample for ${voice}...`);
      const pcmData = await generateVoiceSample(voice);

      // Validate audio data
      if (pcmData.length === 0) {
        throw new Error('No audio data received');
      }

      if (pcmData.length > 500 * 1024) {
        throw new Error(`Audio too large: ${pcmData.length} bytes (max 500KB)`);
      }

      // Create WAV file
      const wavData = createWavFile(pcmData);
      const outputPath = path.join(VOICES_DIR, `${voice}.wav`);

      fs.writeFileSync(outputPath, wavData);
      console.log(`✓ Saved: ${outputPath} (${wavData.length} bytes)`);

      results.success.push(voice);
    } catch (err) {
      console.error(`✗ Failed to generate ${voice}: ${err.message}`);
      results.failed.push({ voice, error: err.message });
    }
  }

  // Summary
  console.log('\n' + '='.repeat(60));
  console.log(`✓ Success: ${results.success.length}/${VOICES.length}`);
  if (results.success.length > 0) {
    console.log(`  ${results.success.join(', ')}`);
  }

  if (results.failed.length > 0) {
    console.log(`✗ Failed: ${results.failed.length}/${VOICES.length}`);
    results.failed.forEach(({ voice, error }) => {
      console.log(`  ${voice}: ${error}`);
    });
  }

  // Validate generated files
  console.log('\n📋 File Validation:');
  for (const voice of results.success) {
    const filePath = path.join(VOICES_DIR, `${voice}.wav`);
    const stats = fs.statSync(filePath);
    const size = stats.size;

    // Validate WAV header
    const header = fs.readFileSync(filePath, { flag: 'r' }).slice(0, 12);
    const isValidWav = 
      header.toString('ascii', 0, 4) === 'RIFF' &&
      header.toString('ascii', 8, 12) === 'WAVE';

    const sizeOk = size > 1024 && size < 500 * 1024;
    const status = isValidWav && sizeOk ? '✓' : '✗';

    console.log(`  ${status} ${voice}.wav: ${size} bytes (WAV: ${isValidWav ? 'valid' : 'invalid'})`);
  }

  console.log('');

  // Exit with appropriate code
  if (results.failed.length > 0) {
    process.exit(1);
  } else {
    console.log('✓ All voice samples generated successfully!');
    process.exit(0);
  }
}

main().catch((err) => {
  console.error('Fatal error:', err);
  process.exit(1);
});

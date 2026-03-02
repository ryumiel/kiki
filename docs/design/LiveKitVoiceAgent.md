# Design: LiveKit Voice Agent with xAI Grok

> **Status:** Stub / Planned
> **Implementation:** `agent-service/src/livekit/` (xAI Grok Realtime integration)
> **Priority:** HIGH
> **Component:** agent-service/src/livekit/

## Problem

The agent service needs real-time voice capabilities:
1. Speech-to-Text (STT) for pilot voice input
2. Text-to-Speech (TTS) for AI responses
3. Intent recognition from transcribed speech
4. Low-latency for cockpit usability

## Solution: xAI Grok Realtime API via LiveKit

xAI provides a Realtime API compatible with LiveKit Agents framework, enabling:
- Streaming STT with word-level timestamps
- Natural TTS with voice selection
- Function calling for tool execution
- Sub-second latency

## Architecture

```
┌─────────────────────────────────────────────────────────────────┐
│                       Agent Service                              │
├─────────────────────────────────────────────────────────────────┤
│                                                                  │
│  ┌─────────────┐      ┌─────────────────────┐                   │
│  │   Pilot     │      │   xAI Grok          │                   │
│  │   Mic       │─────►│   Realtime API      │                   │
│  │   (WebRTC)  │      │   (STT + TTS)       │                   │
│  └─────────────┘      └──────────┬──────────┘                   │
│                                  │                               │
│                                  ▼                               │
│                       ┌─────────────────────┐                   │
│                       │   Intent Handler    │                   │
│                       │   (Function Calls)  │                   │
│                       └──────────┬──────────┘                   │
│                                  │                               │
│                                  ▼                               │
│                       ┌─────────────────────┐                   │
│                       │   Core IPC          │                   │
│                       │   (WebSocket)       │                   │
│                       └─────────────────────┘                   │
│                                                                  │
└─────────────────────────────────────────────────────────────────┘
```

## xAI Realtime API Integration

### Configuration

```typescript
// Configuration sources
// - Secrets: `.env` / injected env vars
XAI_API_KEY=xai-...              // Required: xAI API key

// - Preferences: `<app-data>/config/settings.json`
//   { "xai": { "model": "grok-2-realtime", "voice": "Ara" } }
```

### API Endpoint

xAI Realtime API uses WebSocket connection:
- URL: `wss://api.x.ai/v1/realtime`
- Authentication: Bearer token in header
- Protocol: OpenAI Realtime API compatible

### Session Configuration

```typescript
const sessionConfig = {
  model: "grok-2-realtime",
  modalities: ["text", "audio"],
  instructions: `You are a naval aviation voice assistant for F-14 Tomcat pilots.
    You help with radio communications, checklists, and cockpit procedures.
    Keep responses brief and use proper aviation phraseology.
    When the pilot wants to make a radio call, extract the intent and execute the tool.`,
  voice: "alloy",
  input_audio_format: "pcm16",
  output_audio_format: "pcm16",
  input_audio_transcription: {
    model: "whisper-1"
  },
  tools: [
    {
      type: "function",
      name: "execute_comm",
      description: "Execute a radio communication in DCS",
      parameters: {
        type: "object",
        properties: {
          intent: { type: "string", enum: ["COMMS.TANKER_REQUEST_REFUEL", ...] },
          recipient: { type: "string" },
          callsign: { type: "string" }
        },
        required: ["intent"]
      }
    },
    {
      type: "function", 
      name: "run_checklist",
      description: "Start or advance a checklist",
      parameters: {
        type: "object",
        properties: {
          checklist_id: { type: "string", enum: ["landing", "startup", ...] },
          action: { type: "string", enum: ["start", "next", "abort"] }
        },
        required: ["checklist_id", "action"]
      }
    }
  ]
};
```

## Implementation

### XaiRealtimeClient

```typescript
// agent-service/src/livekit/xai-realtime.ts

import WebSocket from 'ws';

export interface XaiRealtimeConfig {
  apiKey: string;
  model?: string;
  voice?: string;
}

export class XaiRealtimeClient {
  private ws: WebSocket | null = null;
  private config: XaiRealtimeConfig;

  constructor(config: XaiRealtimeConfig) {
    this.config = config;
  }

  async connect(): Promise<void> {
    const url = `wss://api.x.ai/v1/realtime?model=${this.config.model || 'grok-2-realtime'}`;
    
    this.ws = new WebSocket(url, {
      headers: {
        'Authorization': `Bearer ${this.config.apiKey}`,
        'OpenAI-Beta': 'realtime=v1'
      }
    });

    return new Promise((resolve, reject) => {
      this.ws!.on('open', () => {
        this.sendSessionConfig();
        resolve();
      });
      this.ws!.on('error', reject);
    });
  }

  private sendSessionConfig(): void {
    this.ws?.send(JSON.stringify({
      type: 'session.update',
      session: sessionConfig
    }));
  }

  sendAudio(audioData: Buffer): void {
    this.ws?.send(JSON.stringify({
      type: 'input_audio_buffer.append',
      audio: audioData.toString('base64')
    }));
  }

  onTranscript(callback: (text: string) => void): void {
    this.ws?.on('message', (data) => {
      const event = JSON.parse(data.toString());
      if (event.type === 'conversation.item.input_audio_transcription.completed') {
        callback(event.transcript);
      }
    });
  }

  onFunctionCall(callback: (name: string, args: object) => Promise<string>): void {
    this.ws?.on('message', async (data) => {
      const event = JSON.parse(data.toString());
      if (event.type === 'response.function_call_arguments.done') {
        const result = await callback(event.name, JSON.parse(event.arguments));
        this.ws?.send(JSON.stringify({
          type: 'conversation.item.create',
          item: {
            type: 'function_call_output',
            call_id: event.call_id,
            output: result
          }
        }));
      }
    });
  }
}
```

### Audio Capture (Browser/Electron)

For VR headset microphone access, we'll need a browser or Electron client:

```typescript
// Future: desktop-client/src/audio-capture.ts
const audioContext = new AudioContext({ sampleRate: 24000 });
const mediaStream = await navigator.mediaDevices.getUserMedia({ audio: true });
const source = audioContext.createMediaStreamSource(mediaStream);
const processor = audioContext.createScriptProcessor(4096, 1, 1);

processor.onaudioprocess = (e) => {
  const inputData = e.inputBuffer.getChannelData(0);
  const pcm16 = float32ToPcm16(inputData);
  xaiClient.sendAudio(Buffer.from(pcm16.buffer));
};
```

## Simplified MVP Approach

For MVP, skip browser audio capture and use a simpler flow:

1. **Text-based testing first**
   - Agent receives transcript text via WebSocket from core
   - Agent sends to xAI for intent recognition (text mode)
   - Agent returns tool request to core

2. **Add voice later**
   - Integrate xAI Realtime with audio
   - Add desktop client for mic capture

## Implementation Steps

1. Create `XaiRealtimeClient` class
2. Add session configuration with tools
3. Implement function call handling
4. Wire to existing intent recognition
5. Connect tool calls to core IPC
6. Add text-mode fallback for testing

## Dependencies

```json
{
  "dependencies": {
    "ws": "^8.16.0",
    "dotenv": "^16.4.0"
  }
}
```

## Environment Setup

```bash
# .env (gitignored)
XAI_API_KEY=xai-pzZ09CMsu00v4ibgO3OEZMHlAXdQG8LQ2LcwwZRVioS1fx2Xr0dSgZsOgHSnBFjLjoTFBgFqJAkB9Lfc
```

## Success Criteria

- [ ] xAI Realtime connection established
- [ ] Text transcripts processed for intent
- [ ] Function calls trigger tool requests
- [ ] Tool responses sent back to xAI
- [ ] TTS audio generated (future)

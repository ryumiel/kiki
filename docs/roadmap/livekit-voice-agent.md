# LiveKit Voice Agent with xAI Grok

> **Status:** Planned
> **Current implementation surface:** `rio/src/livekit/` (stub / partial integration)
> **Priority:** High
> **Owner area:** `rio/src/livekit/`

## Problem

The Agent Service needs a low-latency voice path that can eventually provide:

1. Speech-to-text for pilot voice input.
2. Text-to-speech for AI responses.
3. Intent recognition from transcribed speech.
4. Cockpit-usable latency.

## Proposed Direction

Use xAI Grok Realtime through a LiveKit-compatible agent integration.

Expected capabilities:

- Streaming STT with timestamps.
- Natural TTS with voice selection.
- Function calling for tool execution.
- Sub-second response targets.

## Architecture Sketch

```text
┌─────────────────────────────────────────────────────────────────┐
│                       Agent Service                             │
├─────────────────────────────────────────────────────────────────┤
│                                                                 │
│  ┌─────────────┐      ┌─────────────────────┐                   │
│  │   Pilot     │      │   xAI Grok          │                   │
│  │   Mic       │─────►│   Realtime API      │                   │
│  │   (WebRTC)  │      │   (STT + TTS)       │                   │
│  └─────────────┘      └──────────┬──────────┘                   │
│                                  │                              │
│                                  ▼                              │
│                       ┌─────────────────────┐                   │
│                       │   Intent Handler    │                   │
│                       │   (Function Calls)  │                   │
│                       └──────────┬──────────┘                   │
│                                  │                              │
│                                  ▼                              │
│                       ┌─────────────────────┐                   │
│                       │   Core IPC          │                   │
│                       │   (WebSocket)       │                   │
│                       └─────────────────────┘                   │
│                                                                 │
└─────────────────────────────────────────────────────────────────┘
```

## Current Constraints

- The `rio/src/livekit/` surface is not yet fully wired into the production audio path.
- TTS remains a future capability rather than an active end-to-end feature.
- MVP sequencing should keep text-mode and tool-calling validation ahead of full audio capture.

## Configuration Shape

```typescript
// Secrets: `.env` / injected env vars
XAI_API_KEY=xai-... // Required: xAI API key

// Preferences: <app-data>/config/settings.json
// { "xai": { "model": "grok-2-realtime", "voice": "Ara" } }
```

Expected realtime endpoint shape:

- URL: `wss://api.x.ai/v1/realtime`
- Authentication: bearer token header
- Protocol: OpenAI Realtime API compatible

## Planned Session Model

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
          intent: { type: "string", enum: ["COMMS.TANKER_REQUEST_REFUEL", "..."] },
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
          checklist_id: { type: "string", enum: ["landing", "startup", "..."] },
          action: { type: "string", enum: ["start", "next", "abort"] }
        },
        required: ["checklist_id", "action"]
      }
    }
  ]
};
```

## Planned Implementation Shape

```typescript
// rio/src/livekit/xai-realtime.ts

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
        Authorization: `Bearer ${this.config.apiKey}`,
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

## MVP Sequencing

1. Validate text-mode intent recognition and tool-calling first.
2. Add `XaiRealtimeClient` with session configuration and function-call handling.
3. Connect tool calls to existing Core IPC.
4. Add full audio capture and realtime transport after text-mode flows are stable.

## Related Docs

- [README.md](README.md)
- [../roadmap/README.md](README.md)
- [../../rio/README.md](../../rio/README.md)
- [../../docs/ipc/desktop-agent-audio.md](../../docs/ipc/desktop-agent-audio.md)

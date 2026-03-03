# Agent Service

The Agent Service is the "AI Lane" of the Jarvis system. It orchestrates voice interaction, intent recognition, and system tool execution via the Rust Core.

## Purpose
- **Voice Orchestration**: Captures pilot audio and interacts with xAI Grok Realtime API.
- **Intent Recognition**: Extracts structured intents (comms, checklists, system actions) from transcripts.
- **Core Coordination**: Dispatches validated tool requests to the Core and handles responses.

## Public API
The Agent Service acts primarily as a WebSocket client to the Core.
- **Target**: `ws://127.0.0.1:7200` (Canonical Core Port)
- **Protocol**: JSON IPC with `{ type, payload }` envelope.
- **Contracts**: Governed by [contracts/](../contracts/).

## Servers
The Agent Service runs two WebSocket servers:
- **Agent WS** (port 7210): Receives tool requests and state updates from the Core.
- **Audio WS** (port 8080): Streams PTT-gated audio from the Launcher for voice processing.

## Dependencies
- **Runtime**: Node.js 18+
- **Key Packages**: `ws` (IPC), `ajv` (Validation).
- **External**: xAI API Key (for Grok Realtime).

## Quickstart
1. Ensure the Core is running on port `7200`.
2. Configure the xAI API key via the Core config (writes `<app-data>/config/.env`):
   - `cargo run --bin naval-aviation-core -- config set xai.api-key sk-your-key`
   - The Launcher injects `XAI_API_KEY` into the Agent Service on startup.
3. Configure xAI preferences in `<app-data>/config/settings.json`:
   - `xai.voice` (e.g., `"Ara"`)
   - `xai.model` (e.g., `"grok-2-realtime"`)
4. Run:
   ```bash
   npm install
   npm run dev
   ```

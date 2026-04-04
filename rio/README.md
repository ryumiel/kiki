# Rio

Rio is the "AI Lane" of the Kiki system. It orchestrates voice interaction, intent recognition, and system tool execution via the Rust Core.

## Purpose
- **Voice Orchestration**: Captures pilot audio and interacts with xAI Grok Realtime API.
- **Intent Recognition**: Extracts structured intents (comms, checklists, system actions) from transcripts.
- **Core Coordination**: Dispatches validated tool requests to the Core and handles responses.

## Public API
Rio acts primarily as a WebSocket client to the Core.
- **Target**: `ws://127.0.0.1:7200` (Canonical Core Port)
- **Protocol**: JSON IPC with `{ type, payload }` envelope.
- **Contracts**: Governed by [contracts/](../contracts/).

## Servers
Rio runs two WebSocket servers:
- **Rio WS** (port 7210): Receives tool requests and state updates from the Core.
- **Audio WS** (port 8080): Streams PTT-gated audio from the Launcher for voice processing.

## Dependencies
- **Runtime**: Node.js 18+
- **Key Packages**: `ws` (IPC), `ajv` (Validation).
- **External**: xAI API Key (for Grok Realtime).

## Resilience
- **Core connection**: `RioCoordinator` reconnects with exponential backoff (3 s base, 30 s cap).
- **xAI Realtime**: Automatic reconnection with exponential backoff on transient WebSocket failures. Pilots see synthetic transcript feedback ("Voice connection lost/restored").

## Quickstart
1. Ensure the Core is running on port `7200`.
2. Configure the xAI API key via the Core config (writes `<app-data>/config/.env`):
   - `cargo run --bin kiki-cli -- config set xai.api-key sk-your-key`
   - The Launcher injects `XAI_API_KEY` into Rio on startup.
3. Configure xAI preferences in `<app-data>/config/settings.json`:
   - `xai.voice` (e.g., `"Ara"`)
   - `xai.model` (optional — if set, sent via `session.update`; if omitted, the API uses its default)
4. Run:
   ```bash
   npm install
   npm run dev
   ```

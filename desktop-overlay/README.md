# Desktop Overlay

VR-friendly desktop overlay for the Jarvis system, providing real-time visual feedback for voice commands, communication grading, and checklist progress.

## Purpose
- **Subtitles**: Displays real-time voice-to-text transcription with confidence coloring.
- **Comm Cards**: Shows graded results of communication intents (A/B/C/F) with diff highlighting.
- **Checklists**: Displays current checklist progress and auto-advances based on telemetry.
- **Warnings**: Shows high-priority system alerts (e.g., "ON SPEED").

## Public API / entry points
- **WebSocket Connection**: Connects to the Rust Core via `ws://127.0.0.1:7200` using the `{ type, payload }` envelope.
- **Main Process**: `electron/main.ts` manages window state, click-through, and WS orchestration.
- **Contracts**: Governed by [shared/contracts/overlay-payload.schema.json](../shared/contracts/overlay-payload.schema.json).

## Dependencies
- **Runtime**: Electron 28+
- **Frontend**: React 18, Vite
- **Networking**: `ws` for Core IPC

## Quickstart
1. Ensure the Rust Core is running (listening on port `7200`).
2. Run the following commands in this directory:
   ```bash
   npm install
   npm run electron:dev
   ```

For full design history, see [docs/design/DesktopOverlay.md](../docs/design/DesktopOverlay.md).

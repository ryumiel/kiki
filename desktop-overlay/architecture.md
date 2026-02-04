# Desktop Overlay Architecture

## Data flow
1. **Core Broadcast**: The Rust Core emits `overlay` events when telemetry or agent state changes.
2. **WS Reception**: The Electron Main process receives the JSON payload via WebSocket (port `7200`).
3. **Renderer Dispatch**: Main process sends the payload to the Renderer process via Electron IPC.
4. **UI Update**: React components (Subtitle, CommCard, Checklist) update their state and trigger animations.

## Key decisions
- **Electron**: Chosen for rapid iteration, cross-platform transparency support, and ease of creating "always-on-top" overlays.
- **Contract-First**: Relies on authoritative schemas for overlay payloads to ensure compatibility with Core updates.
- **React UI**: Used for modular, state-driven rendering of various overlay widgets.

## Non-obvious constraints
- **Canonical Port**: Always connects to the Core on port `7200`.
- **Transparency & Click-through**: The window is configured as transparent and click-through (`setIgnoreMouseEvents`) to avoid interfering with DCS flight controls.
- **VR Compatibility**: Designed with high-contrast, large-font widgets to remain legible in VR mirror windows.

## Failure Modes & Observability
- **CORE_DISCONNECT**: The overlay attempts to reconnect with exponential backoff if the Core connection is lost.
- **RENDERER_CRASH**: Electron Main process monitors the renderer and can trigger a reload if the UI hangs.
- **MISSED_FRAMES**: Checklist updates are state-driven, ensuring no progress is lost if a single network packet is dropped.

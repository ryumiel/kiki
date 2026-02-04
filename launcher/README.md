# Jarvis Launcher

> **Status**: Complete  
> **Location**: `launcher/`  
> **Framework**: Tauri 2.0 + React + TypeScript

Lightweight VR-ready native desktop application for Jarvis. It handles audio capture, PTT detection, process orchestration, and DCS integration.

## Documentation

Full documentation is available in [docs/jarvis-launcher.md](../docs/jarvis-launcher.md).

## Quick Start

```powershell
# Install frontend dependencies
npm install

# Run in development mode
npm run tauri dev
```

## Testing

The launcher uses Playwright for E2E testing, connecting via CDP.

```powershell
# Ensure the app is running (npm run tauri dev) then run:
npm run test:e2e
```

---
For more details on architecture, audio engine, or PTT implementation, see the [main documentation](../docs/jarvis-launcher.md).

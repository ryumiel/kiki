# Jarvis Launcher

> **Status**: Complete  
> **Location**: `launcher/`  
> **Framework**: Tauri 2.0 + React + TypeScript

Lightweight VR-ready native desktop application for Jarvis. It handles audio capture, PTT detection, process orchestration, and DCS integration.

## Documentation

- Entry page: [docs/jarvis-launcher.md](../docs/jarvis-launcher.md)
- Launcher overview: [docs/launcher/README.md](../docs/launcher/README.md)
- Development workflow: [docs/launcher/development.md](../docs/launcher/development.md)
- Operations and troubleshooting: [docs/launcher/operations.md](../docs/launcher/operations.md)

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
# Recommended: uses e2e/playwright.config.ts (global setup + teardown)
npm run test:e2e

# Single spec
npx playwright test --config e2e/playwright.config.ts e2e/specs/ptt-smoke.spec.ts
```

Notes:
- `global-setup.ts` probes `http://127.0.0.1:9222/json/version`.
- If CDP is unavailable, it auto-starts `npm run tauri dev` and waits for readiness.
- If setup started Tauri, teardown kills the spawned process tree after tests finish.

---
For more details on architecture, audio engine, or PTT implementation, see [docs/launcher/README.md](../docs/launcher/README.md).

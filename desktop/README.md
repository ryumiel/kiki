# Kiki Desktop

> **Status**: Complete
> **Location**: `desktop/` (frontend), `crates/kiki-desktop/` (Tauri backend)
> **Framework**: Tauri 2.0 + React + TypeScript

Lightweight VR-ready native desktop application for Kiki. It handles audio capture, PTT detection, process orchestration, and DCS integration.

## Documentation

- Launcher overview: [docs/launcher/README.md](../docs/launcher/README.md)
- Development workflow: [docs/launcher/development.md](../docs/launcher/development.md)
- Operations and troubleshooting: [docs/launcher/operations.md](../docs/launcher/operations.md)

## Quick Start

```powershell
# Install frontend dependencies (from desktop/)
npm install

# Run in development mode (from repo root)
cargo tauri dev
```

## Testing

The desktop app uses Playwright for E2E testing, connecting via CDP.

```powershell
# Recommended: uses e2e/playwright.config.ts (global setup + teardown)
npm run test:e2e

# Single spec
npx playwright test --config e2e/playwright.config.ts e2e/specs/ptt-smoke.spec.ts
```

Notes:
- `global-setup.ts` probes `http://127.0.0.1:9222/json/version`.
- If CDP is unavailable, it auto-starts `cargo tauri dev` and waits for readiness.
- If setup started Tauri, teardown kills the spawned process tree after tests finish.

---
For more details on architecture, audio engine, or PTT implementation, see [docs/launcher/README.md](../docs/launcher/README.md).

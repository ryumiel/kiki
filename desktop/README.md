# Kiki Desktop

> **Status**: Complete
> **Location**: `desktop/` (frontend), `crates/kiki-desktop/` (Tauri backend)
> **Framework**: Tauri 2.0 + React + TypeScript

Lightweight VR-ready native desktop application for Kiki. It handles audio capture, PTT detection, process orchestration, and DCS integration.

## Architecture Boundaries

- React frontend lives under `desktop/src/`.
- Tauri backend commands and desktop integration live under `crates/kiki-desktop/src/`.
- Shared runtime services for desktop and headless live under `crates/kiki-runtime/`.
- Launcher-to-agent audio transport is documented in [docs/ipc/launcher-agent-audio.md](../docs/ipc/launcher-agent-audio.md).

## Runbook and Module Docs

- Setup, run modes, verification, and troubleshooting: [docs/getting-started.md](../docs/getting-started.md)
- Desktop backend command surface and subsystems: [crates/kiki-desktop/src/README.md](../crates/kiki-desktop/src/README.md)
- Shared runtime services, supervision, and PTT runtime: [crates/kiki-runtime/README.md](../crates/kiki-runtime/README.md)
- Audio bridge behavior and failure modes: [docs/ipc/launcher-agent-audio.md](../docs/ipc/launcher-agent-audio.md)
- VAICOM adapter and DCS integration: [crates/kiki-dcs/src/vaicom/README.md](../crates/kiki-dcs/src/vaicom/README.md)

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

## Troubleshooting

- Bring-up issues, mode selection, and port/process conflicts: [docs/getting-started.md](../docs/getting-started.md#troubleshooting)
- Audio bridge failure modes: [docs/ipc/launcher-agent-audio.md](../docs/ipc/launcher-agent-audio.md#failure-modes)
- VR shared-memory transport: [docs/ipc/vr-overlay-shmem.md](../docs/ipc/vr-overlay-shmem.md)

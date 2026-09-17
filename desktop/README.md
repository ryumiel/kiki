# Kiki Desktop

> **Status**: Complete
> **Location**: `desktop/` (frontend), `crates/kiki-desktop/` (Tauri backend)
> **Framework**: Tauri 2.0 + React + TypeScript

Lightweight VR-ready native desktop application for Kiki. It handles audio capture, PTT detection, process orchestration, and DCS integration.

## Architecture Boundaries

- React frontend lives under `desktop/src/`.
- Tauri backend commands and desktop integration live under `crates/kiki-desktop/src/`.
- Shared runtime services for desktop and headless live under `crates/kiki-runtime/`.
- Desktop-to-Rio audio transport is documented in [docs/ipc/desktop-rio-audio.md](../docs/ipc/desktop-rio-audio.md).

## Current UI Model

- Navigation is grouped into **Pre-Flight**, **Settings**, and **Monitor & Debug** surfaces.
- The pre-flight flow centers on **Launch Readiness** and **System Health**.
- Settings surfaces cover **Audio & PTT**, **VR Overlay**, and general configuration.
- Monitor and debugging surfaces include **Voice HUD**, **Radio Panel**, **Action Feedback**,
  **Session Timeline**, **Callability**, and **Intent Testing**.
- Frontend state is partitioned by ownership under `desktop/src/stores/`:
  - `useConnectionStore` owns Core lifecycle, heartbeat/reconnect handling, staged hydration, and retry state.
  - `useConnectivityStore` owns source connectivity and process status.
  - `useFlightStore` owns comms, flight context, PTT state, and nullable audio health seeded or
    updated from accepted raw `UnifiedState.audio` snapshots, then maintained by live
    `audio-health` events.
  - `useWorldStore` keeps raw `UnifiedState` compatibility for Telemetry/raw state inspection and
    the temporary Dashboard WOW BIOS exception; it is not the pilot-facing lifecycle or domain owner.
  - `useSessionStore` owns live session event streams, transcript messages, Rio status, and PTT
    session correlation.
  - `useUiStore` owns local UI state such as active navigation, device selections, drawers, copy
    feedback, and developer PTT overrides.
  - `useToastStore` owns transient frontend notification messages and dismissal state.
- Cross-module signal ownership and event correlation live in
  [docs/arch/ui-observability.md](../docs/arch/ui-observability.md).
- VR configuration exposes built-in overlay profiles (`Minimal`, `Standard`, `Full HUD`,
  `Custom`) plus live preview; runtime behavior lives in [docs/arch/vr-system.md](../docs/arch/vr-system.md).

## Runbook and Module Docs

- Setup, run modes, verification, and troubleshooting: [docs/getting-started.md](../docs/getting-started.md)
- Desktop backend command surface and subsystems: [crates/kiki-desktop/src/README.md](../crates/kiki-desktop/src/README.md)
- Shared runtime services, supervision, and PTT runtime: [crates/kiki-runtime/README.md](../crates/kiki-runtime/README.md)
- Audio bridge behavior and failure modes: [docs/ipc/desktop-rio-audio.md](../docs/ipc/desktop-rio-audio.md)
- UI feedback surfaces and signal ownership: [docs/arch/ui-observability.md](../docs/arch/ui-observability.md)
- VAICOM adapter and DCS integration: [crates/kiki-dcs/src/vaicom/README.md](../crates/kiki-dcs/src/vaicom/README.md)

## Quick Start

```powershell
# Install frontend dependencies (from desktop/)
npm install

# Run in development mode (from repo root)
npm exec --prefix desktop -- tauri dev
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
- If CDP is unavailable, it auto-starts `cargo tauri dev`; the Windows debug build applies the CDP browser arguments programmatically, while the harness supplies a unique temporary WebView2 profile to that child only, then waits for readiness.
- Startup stdout and stderr are retained at `desktop/test-results/tauri-e2e.stdout.log` and `desktop/test-results/tauri-e2e.stderr.log`; startup failures include bounded log tails and their paths.
- If setup started Tauri, teardown removes only its temporary profile after confirming the spawned process tree stopped. If shutdown is uncertain, it retains that exact profile and warns with its path; manually remove it only after confirming the related processes have stopped. A pre-existing CDP endpoint is reused and is not owned or cleaned by the harness.

## Troubleshooting

- Bring-up issues, mode selection, and port/process conflicts: [docs/getting-started.md](../docs/getting-started.md#troubleshooting)
- Audio bridge failure modes: [docs/ipc/desktop-rio-audio.md](../docs/ipc/desktop-rio-audio.md#failure-modes)
- VR shared-memory transport: [docs/ipc/vr-overlay-shmem.md](../docs/ipc/vr-overlay-shmem.md)

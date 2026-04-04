# VR-Native Operator Experience Roadmap

> **Status:** Complete
> **Affected areas:** `desktop/`, `crates/kiki-desktop/`, `crates/kiki-runtime/`, `crates/kiki-vr/`, `crates/kiki-vr-compositor/`, `openxr-layer/`

## Goal

Make Kiki feel designed for VR-first operation, with the desktop app acting as the setup,
readiness, and debugging surface rather than a required second cockpit during normal use.

## Why This Is A Roadmap Item

This work crosses the desktop frontend, Tauri backend, runtime supervision, VR compositor, OpenXR
layer, and operator workflow. The baseline UX is already implemented, but the remaining gaps still
affect whether the system feels complete and operable for first-time setup and real VR sessions.

## Closeout

All exit criteria are met or absorbed:

- Protocol v4 multi-consumer transport is implemented and tested in CI
  ([ADR-014](../adr/adr-014-vr-overlay-shm-multi-reader-protocol.md)). `SHM_VERSION = 4`
  with four frame slots and two fixed consumer reservations (OpenXR and Preview).
- CI exercises both the C++ OpenXR `shmem_smoke` target and the Rust conformance tests.
- `crates/kiki-vr-compositor/architecture.md` updated to reflect Protocol v4.
- The first-run onboarding flow scope (mic selection, PTT binding, VR profile setup) is
  planned to be absorbed by the Desktop UI Setup mode
  ([desktop-ui-and-api-surface-reorganization.md](desktop-ui-and-api-surface-reorganization.md)),
  which is planned to combine readiness checks and essential settings in a single guided
  screen.

Durable results live in [../../desktop/README.md](../../desktop/README.md),
[../arch/ui-observability.md](../arch/ui-observability.md),
[../arch/vr-system.md](../arch/vr-system.md), and
[../ipc/vr-overlay-shmem.md](../ipc/vr-overlay-shmem.md).

## Related Docs

- [../../desktop/README.md](../../desktop/README.md)
- [../arch/ui-observability.md](../arch/ui-observability.md)
- [../arch/vr-system.md](../arch/vr-system.md)
- [../ipc/vr-overlay-shmem.md](../ipc/vr-overlay-shmem.md)
- [../adr/adr-014-vr-overlay-shm-multi-reader-protocol.md](../adr/adr-014-vr-overlay-shm-multi-reader-protocol.md)
- [../adr/adr-005-headless-core-mode.md](../adr/adr-005-headless-core-mode.md)


# VR-Native Operator Experience Roadmap

> **Status:** Complete
> **Affected areas:** `desktop/`, `crates/kiki-desktop/`, `crates/kiki-runtime/`, `crates/kiki-vr/`, `crates/kiki-vr-compositor/`, `openxr-layer/`

## Goal

Make Kiki feel designed for VR-first operation, with the desktop app acting as the setup,
readiness, and debugging surface rather than a required second cockpit during normal use.

## Why This Is A Roadmap Item

This work crossed the desktop frontend, Tauri backend, runtime supervision, VR compositor,
OpenXR layer, and operator workflow. The intended outcome was broad enough to require
project-level sequencing, but it is now complete; this file remains only as a compact
roadmap pointer until completed roadmap file retirement is approved.

## Current Status

Complete. Protocol v4 multi-consumer transport is implemented and tested in CI, the VR
compositor architecture reflects Protocol v4, and the desktop/VR ownership model now lives
in the owning architecture, IPC, and module docs.

The remaining first-run onboarding scope (mic selection, PTT binding, VR profile setup) is
not active work in this completed roadmap item. It is absorbed by the Desktop UI Setup mode
scope in [desktop-ui-and-api-surface-reorganization.md](desktop-ui-and-api-surface-reorganization.md).

## Pilot-Visible Outcomes

- VR overlay rendering works through the Rust compositor and OpenXR layer without making the
  desktop app the in-cockpit operating surface.
- Desktop remains the setup, readiness, settings, preview, and debugging surface.
- VR shared-memory behavior is covered by Protocol v4 producer/consumer tests and smoke
  validation.

## Technical Enablers

- Protocol v4 shared memory uses four coherent frame slots with fixed OpenXR and Preview
  consumer reservations.
- The Rust compositor publishes atlas and layout data for the OpenXR layer and preview
  consumer.
- CI exercises both the C++ OpenXR `shmem_smoke` target and Rust conformance tests.
- VR configuration, live preview, and built-in overlay profiles are documented in the
  desktop and VR architecture docs.

## Key Risks / Unknowns

No active delivery risks remain for this roadmap item. Future VR protocol changes, setup
flow work, or overlay UX refinements should be tracked in their owning docs or in a new
roadmap item if they become project-level sequencing concerns.

## Dependencies

- [../../desktop/README.md](../../desktop/README.md)
- [../arch/ui-observability.md](../arch/ui-observability.md)
- [../arch/vr-system.md](../arch/vr-system.md)
- [../ipc/vr-overlay-shmem.md](../ipc/vr-overlay-shmem.md)
- [../adr/adr-014-vr-overlay-shm-multi-reader-protocol.md](../adr/adr-014-vr-overlay-shm-multi-reader-protocol.md)
- [../adr/adr-005-headless-core-mode.md](../adr/adr-005-headless-core-mode.md)
- [desktop-ui-and-api-surface-reorganization.md](desktop-ui-and-api-surface-reorganization.md)

## Exit Criteria

All exit criteria are met or absorbed:

- Protocol v4 multi-consumer transport is implemented and tested in CI
  ([ADR-014](../adr/adr-014-vr-overlay-shm-multi-reader-protocol.md)). `SHM_VERSION = 4`
  uses four frame slots and two fixed consumer reservations (OpenXR and Preview).
- CI exercises both the C++ OpenXR `shmem_smoke` target and the Rust conformance tests.
- `crates/kiki-vr-compositor/architecture.md` reflects Protocol v4.
- First-run onboarding scope is absorbed by the Desktop UI Setup mode roadmap item.

## Non-Goals

- Tracking active Desktop UI Setup mode delivery.
- Reopening Protocol v4 design decisions that now live in ADR-014 and the VR IPC docs.
- Storing phase history, implementation logs, or issue-by-issue progress for completed VR
  work.

## Closeout Rule

Durable results already live in the desktop, VR architecture, VR IPC, and ADR docs linked
above. If completed roadmap file retirement is approved later, delete this file and keep the
compact completion marker in [README.md](README.md#vr-native-operator-experience).

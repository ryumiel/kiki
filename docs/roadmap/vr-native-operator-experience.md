# VR-Native Operator Experience Roadmap

> **Status:** Complete
> **Affected areas:** `desktop/`, `crates/kiki-desktop/`, `crates/kiki-runtime/`, `crates/kiki-vr/`, `crates/kiki-vr-compositor/`, `openxr-layer/`

## Goal

Make Kiki feel designed for VR-first operation, with the desktop app acting as the setup,
readiness, and debugging surface rather than a required second cockpit during normal use.

## Why This Is A Roadmap Item

This work crossed the desktop frontend, Tauri backend, runtime supervision, VR compositor,
OpenXR layer, and operator workflow. It remains here only as a compact completed-roadmap
pointer until completed roadmap file retirement is approved.

## Current Status

Complete. The durable Protocol v4 transport result is owned by
[ADR-014](../adr/adr-014-vr-overlay-shm-multi-reader-protocol.md),
[VR overlay shared memory IPC](../ipc/vr-overlay-shmem.md), and
[vr-compositor architecture](../../crates/kiki-vr-compositor/architecture.md).

The remaining first-run onboarding scope is not active work in this completed item. It is
absorbed by the Desktop UI Setup mode scope in
[desktop-ui-and-api-surface-reorganization.md](desktop-ui-and-api-surface-reorganization.md).

## Pilot-Visible Outcomes

Kiki is usable as a VR-first companion without requiring the desktop app as a second
cockpit surface during normal operation.

## Technical Enablers

See the owning ADR, IPC, and module architecture docs linked in [Current Status](#current-status).
Implementation details are intentionally not repeated in this completed roadmap item.

## Key Risks / Unknowns

No active delivery risks remain for this roadmap item. Future setup flow work belongs to
the Desktop UI Setup mode roadmap item; future VR protocol or overlay architecture work
should live in its owning docs or a new roadmap item if it becomes project-level sequencing.

## Dependencies

- [../../desktop/README.md](../../desktop/README.md)
- [../arch/ui-observability.md](../arch/ui-observability.md)
- [../ipc/vr-overlay-shmem.md](../ipc/vr-overlay-shmem.md)
- [../adr/adr-014-vr-overlay-shm-multi-reader-protocol.md](../adr/adr-014-vr-overlay-shm-multi-reader-protocol.md)
- [desktop-ui-and-api-surface-reorganization.md](desktop-ui-and-api-surface-reorganization.md)
- [../../crates/kiki-vr-compositor/architecture.md](../../crates/kiki-vr-compositor/architecture.md)

## Exit Criteria

Met or absorbed. Durable results are represented by the owning docs linked above, and
first-run onboarding follow-through is absorbed by Desktop UI Setup mode.

## Non-Goals

- Tracking active Desktop UI Setup mode delivery.
- Repeating Protocol v4 field counts, consumer roles, CI details, or implementation history.
- Storing phase history, implementation logs, or issue-by-issue progress for completed VR work.

## Closeout Rule

If completed roadmap file retirement is approved later, delete this file and keep the
compact completion marker in [README.md](README.md#vr-native-operator-experience).

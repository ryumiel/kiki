# VR-Native Operator Experience Roadmap

> **Status:** Active follow-through
> **Affected areas:** `desktop/`, `crates/kiki-desktop/`, `crates/kiki-runtime/`, `crates/kiki-vr/`, `crates/kiki-vr-compositor/`, `openxr-layer/`

## Goal

Make Kiki feel designed for VR-first operation, with the desktop app acting as the setup,
readiness, and debugging surface rather than a required second cockpit during normal use.

## Why This Is A Roadmap Item

This work crosses the desktop frontend, Tauri backend, runtime supervision, VR compositor, OpenXR
layer, and operator workflow. The baseline UX is already implemented, but the remaining gaps still
affect whether the system feels complete and operable for first-time setup and real VR sessions.

## Current Status

The core UX baseline is already implemented:

- desktop navigation and pilot-facing views now live in [../../desktop/README.md](../../desktop/README.md)
- UI signal ownership and feedback behavior now live in [../arch/ui-observability.md](../arch/ui-observability.md)
- VR runtime behavior, profiles, health, and live preview now live in [../arch/vr-system.md](../arch/vr-system.md)
- the desktop/headless runtime split is complete and documented in
  [ADR-005](../adr/adr-005-headless-core-mode.md)

What remains open:

- the Protocol v4 multi-consumer transport is implemented and tested. `SHM_VERSION = 4` is live
  with four frame slots, two fixed consumer reservations (OpenXR and Preview), and seqlock commit
  markers. CI exercises both the C++ OpenXR `shmem_smoke` target and the Rust conformance tests.
  See [ADR-014](../adr/adr-014-vr-overlay-shm-multi-reader-protocol.md) for the design rationale.
- CI coverage for Protocol v4 is in place, and `crates/kiki-vr-compositor/architecture.md` has
  been updated to reflect the Protocol v4 design.
- the desktop app has Launch Readiness and settings surfaces, but there is still no guided
  first-run onboarding flow for microphone, PTT, and VR setup. No implementation exists. Minimum
  viable scope: mic selection, PTT binding, and VR profile selection (when VR is detected). The
  flow should wrap existing settings components in a sequential wizard rather than duplicate them.

## Pilot-Visible Outcomes

When this roadmap item closes:

- VR pilots can rely on Kiki without needing monitor-driven workflow during normal use
- operators can preview and inspect the overlay while the OpenXR layer is also consuming live data
- first-time setup feels guided rather than expert-only
- a new install can reach a working microphone, bound PTT input, selected VR profile, and ready
  launch surface without manual doc-driven setup

## Technical Enablers

- a one-producer, multi-consumer replacement for the current shared-memory reader model, or an
  equivalent design that gives Preview and the OpenXR layer independent read state
- a verification ladder for the Protocol v4 transport: Rust conformance and regression tests,
  OpenXR reader smoke coverage, contract and desktop checks, and a CI path that exercises the
  same boundaries the local verification guide expects operators and reviewers to run
- onboarding flow ownership across desktop settings, Launch Readiness, microphone selection, PTT
  capture, and VR profile setup
- clear handoff between onboarding, saved settings, runtime health signals, and the existing
  desktop/VR readiness surfaces

## Key Risks / Unknowns

- multi-consumer SHM changes could affect protocol complexity, consumer synchronization, and the
  current simplicity of the producer path
- onboarding can drift into a thin wrapper around existing settings rather than a true guided path
- the right onboarding boundary is still a product decision: how much should be required before the
  pilot reaches Launch Readiness versus handled as optional follow-up configuration

## Dependencies

- [../../desktop/README.md](../../desktop/README.md)
- [../arch/ui-observability.md](../arch/ui-observability.md)
- [../arch/vr-system.md](../arch/vr-system.md)
- [../ipc/vr-overlay-shmem.md](../ipc/vr-overlay-shmem.md)
- [../adr/adr-014-vr-overlay-shm-multi-reader-protocol.md](../adr/adr-014-vr-overlay-shm-multi-reader-protocol.md)
- [../adr/adr-005-headless-core-mode.md](../adr/adr-005-headless-core-mode.md)

## Exit Criteria

- Preview and the OpenXR layer can run at the same time without corrupting, starving, or
  desynchronizing overlay data — met by the Protocol v4 implementation
- CI automatically exercises the Rust Protocol v4 tests and the OpenXR `shmem_smoke` target —
  met; `crates/kiki-vr-compositor/architecture.md` updated to reflect Protocol v4
- the local verification guide names the same VR-focused checks CI relies on
- the onboarding flow guides microphone selection, PTT binding, and VR profile setup on first run
- a new user can reach the existing Launch Readiness surface with a working baseline configuration
  without relying on external setup docs
- owning docs are updated so this roadmap item no longer carries durable implementation detail

## Non-Goals

- re-documenting completed desktop, VR, or headless-runtime behavior here
- storing implementation history or completed phase logs in roadmap form
- turning this file into the source of truth for desktop layout, VR rendering internals, or SHM
  protocol details

## Closeout Rule

When the remaining follow-through is complete, update [README.md](README.md), move any new durable
behavior into [../../desktop/README.md](../../desktop/README.md),
[../arch/ui-observability.md](../arch/ui-observability.md),
[../arch/vr-system.md](../arch/vr-system.md), and [../ipc/vr-overlay-shmem.md](../ipc/vr-overlay-shmem.md),
then delete or reduce this file so it only reflects any still-open follow-up work.

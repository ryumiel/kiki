# UX Overhaul Roadmap

> **Status:** Active follow-through (`5.2` and `5.3` remain open)
> **Target:** VR-first experience with desktop acting as the configuration and debugging surface

## Current Baseline

The completed phases of the UX overhaul now live in owning docs rather than this roadmap:

- desktop launcher layout, navigation, and current pilot-facing views:
  [../../desktop/README.md](../../desktop/README.md)
- UI feedback surfaces, event correlation, and signal ownership:
  [../arch/ui-observability.md](../arch/ui-observability.md)
- VR overlay runtime behavior, live preview, health, and profiles:
  [../arch/vr-system.md](../arch/vr-system.md)
- headless core split and runtime boundary:
  [../adr/adr-005-headless-core-mode.md](../adr/adr-005-headless-core-mode.md)

This file now tracks only the remaining UX milestone work that still affects planning.

## Remaining Work

### 5.2 Multi-Consumer SHM

The current shared-memory producer is reliable for one consumer at a time, but Preview and the
OpenXR layer still compete for the same effective reader slot.

- **Problem:** the current transport blocks the intended workflow of simultaneous desktop preview
  and in-headset overlay consumption.
- **Open design space:** either per-consumer named SHM regions or a multi-reader buffer design
  with explicit reader cursors.
- **Dependencies:** [../ipc/vr-overlay-shmem.md](../ipc/vr-overlay-shmem.md),
  [../arch/vr-system.md](../arch/vr-system.md), and
  [../tech-debt/vr-shm-multi-consumer.md](../tech-debt/vr-shm-multi-consumer.md).
- **Exit criteria:** Preview and the OpenXR layer can run at the same time without corrupting,
  starving, or desynchronizing overlay data.

### 5.3 First-Run Onboarding Wizard

The launcher still assumes a technically confident pilot who can configure microphone, PTT, and
VR settings from the full UI without guidance.

- **Problem:** first-run setup still lands users in an expert-oriented surface instead of a guided
  path to a working configuration.
- **Scope:** guided microphone selection with live level, PTT capture, VR profile selection, and
  a clean handoff into Launch Readiness.
- **Dependencies:** [../../desktop/README.md](../../desktop/README.md),
  [../arch/ui-observability.md](../arch/ui-observability.md), and
  [../arch/vr-system.md](../arch/vr-system.md).
- **Exit criteria:** a new install can reach a working mic, bound PTT input, selected VR profile,
  and a ready Launch Readiness surface without needing manual doc-driven setup.

## Non-Goals

- re-documenting completed phases `0-4` or `5.1` here
- keeping review transcripts, completed task logs, or implementation history in roadmap form
- turning this file into the source of truth for desktop or VR runtime behavior

## Closeout Rule

When either remaining phase completes, update [README.md](README.md), move durable behavior into
the owning docs, and remove any newly stale completed-phase detail from this file.

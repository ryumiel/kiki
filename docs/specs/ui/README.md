# UI Specs

> Status: active spec
> Scope: desktop UI, VR UI, UI-facing data models, example payloads, and state behavior

This folder defines the intended Kiki UI surfaces in a way that is useful to design, implementation, and testing at the same time.

The documents here are intentionally self-contained. Each document explains:

- what UI surface or model exists
- what data it consumes
- where that data comes from
- how the UI is expected to interpret it
- what examples and edge states matter

Use this folder when you need product-facing UI behavior. For current system architecture, see `../../arch/`. For wire contracts and schemas, see `../../../contracts/`.

## Document Map

- `designer-handoff.md` — external designer entry point with glossary, visual baseline, non-negotiable constraints, and expected mockup outputs
- `desktop-ui.md` — desktop launcher surfaces, grouped by shell, operations, configuration, debug, and testing
- `vr-ui.md` — VR overlay widgets, layout model, prioritization rules, and desktop preview/config relationship
- `ui-data-models.md` — UI-relevant state and event models, ownership, transports, and consumers
- `ui-example-payloads.md` — concrete example payloads and snapshots for designers, engineers, and tests
- `ui-state-matrix.md` — key user-visible states and the expected UI response across desktop and VR surfaces

If this package is being sent outside the engineering team, start with `designer-handoff.md` and send the entire `docs/specs/ui/` folder as one set.

## Design Intent

Kiki has two primary UI entry points:

1. desktop UI for setup, monitoring, configuration, and debug
2. VR UI for in-headset runtime feedback during flight

The two surfaces share contracts and state, but they are not the same product surface.

Desktop UI is responsible for:

- launch readiness and system health
- live operational monitoring
- settings and device configuration
- detailed debug and test workflows

VR UI is responsible for:

- low-latency pilot-facing feedback in headset
- placement of overlays inside the cockpit field of view
- prioritization, suppression, and persistence of critical information

## State Ownership Model

Kiki UI consumes three broad categories of state:

| Category | Examples | Primary owner |
| --- | --- | --- |
| server-authoritative snapshot state | unified world state, process status, audio health | runtime/Core exposed through Tauri commands and events |
| session event streams | recognition partials, PTT lifecycle, UX events, transcript updates | runtime event emitters |
| local UI state | active tab, modal visibility, copy feedback, dev toggles | desktop frontend stores |

This mirrors the desktop stores under `desktop/src/stores/`:

- `worldStore.ts` for authoritative runtime-backed state
- `sessionStore.ts` for live session event streams
- `uiStore.ts` for purely local UI state

## Canonical Inputs

These documents are grounded in the current desktop and VR implementation plus the current contracts.

Primary source files include:

- `desktop/src/App.tsx`
- `desktop/src/components/views/`
- `desktop/src/components/layout/`
- `desktop/src/components/settings/`
- `desktop/src/components/audio/`
- `desktop/src/components/overlay/`
- `desktop/src/stores/`
- `contracts/ui-event-*.schema.json`
- `contracts/overlay-payload.schema.json`
- `contracts/unified-state.schema.json`
- `contracts/vr-overlay-shmem.schema.json`

Complementary architecture docs:

- `../../arch/ui-observability.md`
- `../../arch/vr-system.md`
- `../../ipc/vr-overlay-shmem.md`
- `../../../desktop/README.md`

## How To Use This Spec Set

If you are:

- designing mockups outside the codebase: start with `designer-handoff.md`
- designing screens: start with `desktop-ui.md` or `vr-ui.md`
- implementing UI behavior: read the matching surface doc and then `ui-data-models.md`
- creating fixtures or tests: start with `ui-example-payloads.md`
- reviewing loading/empty/error behavior: use `ui-state-matrix.md`

## Related Documents

- `../README.md` for the full specs bucket
- `../../arch/ui-observability.md` for current UI signal ownership and pilot-feedback boundaries
- `../../arch/vr-system.md` for current VR runtime architecture and preview behavior
- `../../../desktop/README.md` for the desktop module overview

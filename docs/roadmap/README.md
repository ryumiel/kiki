# Roadmap

Project-level direction for Kiki. This document tracks active roadmap items, near-term follow-up
work, and future ideas that still affect planning. It is not a day-to-day task log, changelog,
or architecture deep dive; durable implementation details live in [docs/arch/overview.md](../arch/overview.md),
[docs/adr/README.md](../adr/README.md), module docs, and [docs/tech-debt/README.md](../tech-debt/README.md).
Retired roadmap item implementation history belongs in owning docs or git history, not here.

## Current Baseline

- Phases 21-25 are complete. The current comms integration baseline lives in
  [vaicom-comms-model.md](../arch/vaicom-comms-model.md),
  [vaicom-dcs-udp.md](../ipc/vaicom-dcs-udp.md), and
  [vaicom-and-dcs.md](../knowledge/vaicom-and-dcs.md).
- Completed desktop launcher surfaces now live in [../../desktop/README.md](../../desktop/README.md).
- Completed UI signal and feedback behavior now lives in [../arch/ui-observability.md](../arch/ui-observability.md).
- UX overhaul phases 0-4 and phase 5.1 are complete. The remaining open UX work is phase 5.2
  multi-consumer SHM and phase 5.3 onboarding. See [ux-overhaul.md](ux-overhaul.md).
- Headless core mode is complete and now defines the desktop/headless runtime split. See
  [ADR-005](../adr/adr-005-headless-core-mode.md).
- Current audio/PTT behavior, VR preview transport, and parameterized Vosk recognition now live
  in [audio-and-ptt.md](../arch/audio-and-ptt.md), [vr-system.md](../arch/vr-system.md), and
  [vosk-intent-recognizer.md](../../crates/kiki-speech/vosk-intent-recognizer.md#two-stage-grammar-swap).

## Roadmap Folder Shape

- `README.md` is the roadmap index: active roadmap items, short baseline context, and unscheduled
  ideas that still affect sequencing.
- Each active or genuinely planned roadmap item gets a single doc with status, problem statement,
  remaining work, dependencies, exit criteria, and the owning docs that must be updated when the
  roadmap item closes. Use the [roadmap item template](../guidelines/roadmap-item-template.md)
  when creating new items.
- Reports, architecture deep dives, code sketches, and completed phase logs do not stay in
  `docs/roadmap/` once their durable conclusions land elsewhere.
- When a roadmap item completes, move its durable results into `docs/arch/`, `docs/ipc/`,
  `docs/specs/`, `docs/adr/`, `docs/tech-debt/`, or module docs, then delete the stale roadmap
  artifact.

## Active Roadmap Items

### UX Overhaul (Phases 5.2-5.3 remaining)

VR-first UX improvement across the desktop launcher and VR overlay. The foundational UX phases
are complete; the remaining work is the architecture and operability follow-through that still
blocks the full target experience.

Open roadmap item focus:
- Phase 5.2 Multi-Consumer SHM: allow Preview and the OpenXR layer to consume the overlay stream
  simultaneously without data loss. See [ux-overhaul.md](ux-overhaul.md#52-multi-consumer-shm)
  and [vr-shm-multi-consumer.md](../tech-debt/vr-shm-multi-consumer.md).
- Phase 5.3 First-Run Onboarding Wizard: guide microphone, PTT, and VR profile setup on first
  launch. See [ux-overhaul.md](ux-overhaul.md#53-first-run-onboarding-wizard).

## Planned Roadmap Items

### LiveKit Voice Agent

Planned provider-backed realtime voice path for the Agent Service with staged rollout from
tool-calling validation to full audio I/O and operability. See
[livekit-voice-agent.md](livekit-voice-agent.md).

### Flight Phase Filtering

Add phase-based intent gating so impossible requests are rejected by flight context rather than
routed optimistically. The required flight-phase inputs already exist; the remaining work is to
encode rules by intent category. See [ADR-007](../adr/adr-007-intent-routing-radio-gating.md).

### Custom DCS Lua Telemetry Gaps

Group A telemetry is complete. The next phase is Group B slow systems such as electrical,
hydraulics, caution lights, and other fields still missing or unreliable via current sources. See
[vaicom-comms-model.md](../arch/vaicom-comms-model.md) and
[ADR-008](../adr/adr-008-dcs-source-selection.md).

### Recipient Unit-Type Discrimination

Refine recipient compatibility so carrier-only intents do not resolve against shore ATC when both
share the same broader category. See [ADR-007](../adr/adr-007-intent-routing-radio-gating.md).

## Related Tech Debt

- [VR SHM multi-consumer gap](../tech-debt/vr-shm-multi-consumer.md) - the current shared-memory
  transport only supports one reliable consumer at a time.

## Future Ideas

These ideas are intentionally unscheduled. Keep them here only while they help future roadmap
planning.

- **Multi-aircraft support** - Generic field namespace in Core with per-airframe mapping tables
  in adapters. See [ADR-008](../adr/adr-008-dcs-source-selection.md#multi-aircraft-architecture-concept).
- **Multiplayer safety** - DCS Lua export has MP permission gates; a multiplayer-safe mode needs
  explicit awareness of which data is available in each context.
- **Map-aware ATC filtering** - Restrict ATC grammar to the current or nearest airfield based on
  DCS telemetry. See [vosk-intent-recognizer.md future work](../../crates/kiki-speech/vosk-intent-recognizer.md#future-work).
- **Configurable theme presets** - `theme_preset` exists in VR settings, but only the default
  preset is supported end to end.

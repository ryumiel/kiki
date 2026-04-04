# Roadmap

Project-level direction for Kiki. This index tracks the major roadmap items for the project as a
whole and marks where each one stands today. It is not an issue tracker, changelog, or phase log;
durable implementation detail belongs in [../arch/overview.md](../arch/overview.md),
[../adr/README.md](../adr/README.md), module docs, and [../tech-debt/README.md](../tech-debt/README.md).

## Status Legend

- `Complete` - the roadmap item delivered its intended outcome; durable results now live in owning
  docs
- `Active` - currently in delivery and still changing project sequencing
- `Active follow-through` - the core outcome shipped, but important follow-through remains
- `Planned` - committed direction, not yet in active delivery
- `Exploratory` - worth shaping, but not yet committed as active roadmap work

## Current Baseline

- Kiki now runs on the shared runtime plus domain-crates architecture described in
  [../arch/overview.md](../arch/overview.md).
- The current comms baseline is VAICOM-centered and already covers the major post-MVP DCS
  integration outcomes. See [../arch/vaicom-comms-model.md](../arch/vaicom-comms-model.md),
  [../ipc/vaicom-dcs-udp.md](../ipc/vaicom-dcs-udp.md), and
  [../knowledge/vaicom-and-dcs.md](../knowledge/vaicom-and-dcs.md).
- The desktop launcher, VR overlay runtime, headless split, and speech pipeline foundations are
  already in place. See [../../desktop/README.md](../../desktop/README.md),
  [../arch/vr-system.md](../arch/vr-system.md),
  [../arch/audio-and-ptt.md](../arch/audio-and-ptt.md), and
  [ADR-005](../adr/adr-005-headless-core-mode.md).

## Roadmap Item Inventory

Foundations and structural health are sequenced before feature follow-through. New features built
on unresolved error propagation, incomplete CI coverage, or opaque observability carry hidden
risk; fixing the substrate first reduces that risk for everything that follows.
See [Delivery Sequencing](#delivery-sequencing) for the current wave ordering.

### Unstructured Error Types

- **Status:** `Complete`
- **Outcome:** Replace stringly-typed error propagation workspace-wide so error paths are
  machine-inspectable, testable, and meaningful to callers without parsing strings.
- **Owning docs:** [../guidelines/review-rust.md](../guidelines/review-rust.md),
  [../../crates/kiki-api/README.md](../../crates/kiki-api/README.md),
  [../../crates/kiki-runtime/README.md](../../crates/kiki-runtime/README.md),
  [../../crates/kiki-tools/README.md](../../crates/kiki-tools/README.md),
  [../../crates/kiki-headless/README.md](../../crates/kiki-headless/README.md), and
  [../../crates/kiki-speech/README.md](../../crates/kiki-speech/README.md).
- **Closeout note:** Library-facing stringly error boundaries were replaced with typed errors
  across the migrated crates. The remaining `Box<dyn Error>` seams are documented as intentional
  process-entry or trait-object erasure in the owning module docs above.

### CI and Contract Confidence

- **Status:** `Complete`
- **Outcome:** CI exercises all workspace crates on every merge and cross-module contracts are
  validated automatically, so regressions and schema drift are caught before they reach a mission.
- **Roadmap doc:** [ci-and-contract-confidence.md](ci-and-contract-confidence.md)
- **Owning docs:** [../../contracts/](../../contracts/),
  [../../.github/workflows/ci.yml](../../.github/workflows/ci.yml),
  [../ipc/core-rio.md](../ipc/core-rio.md), and
  [../../CONTRIBUTING.md](../../CONTRIBUTING.md).
- **Closeout note:** All seven exit criteria are closed. Unified-state schema validation (PR
  #20), ToolSchemaValidator tests, capability stream schemas, stream-frame payload
  constraining, TypeScript state type codegen (PR #24), cross-language fixture integration
  test (PR #27), and speech integration test CI path resolution are all complete. The Vosk
  model was already provisioned via Git LFS; 32 speech tests now execute against the real
  model in CI with hard-fail on missing model.

### Operational Infrastructure Maturity

- **Status:** `Complete`
- **Outcome:** Bring logging, network security, health reporting, and runtime observability to
  production grade across both Rust and TypeScript sides so the system can be operated and diagnosed
  under real conditions.
- **Roadmap doc:** [operational-infrastructure-maturity.md](operational-infrastructure-maturity.md)
- **Owning docs:** [../arch/overview.md](../arch/overview.md),
  [../ipc/core-rio.md](../ipc/core-rio.md),
  [../arch/rio-boundary.md](../arch/rio-boundary.md), and
  [../adr/adr-011-ipc-auth-token.md](../adr/adr-011-ipc-auth-token.md).
- **Closeout note:** All eight exit criteria are closed: Rust logging migration (PRs #29-30),
  TypeScript pino logging (PR #31), loopback-default binding (PR #32), CI auditing (PR #33),
  IPC auth token (PR #35), and `/health` subsystem liveness with real-time staleness (PR #36).

### Natural and Low-Latency Voice Control

- **Status:** `Active follow-through`
- **Outcome:** Pilots can use natural phrasing and still get low-latency, dependable control for
  time-critical radio and system interactions.
- **Roadmap doc:** [natural-and-low-latency-voice-control.md](natural-and-low-latency-voice-control.md)
- **Current baseline:** local speech handling, structured command parsing, parameterized grammar
  swap, dynamic radio grammar, and the two-lane local-versus-agent model are already in place.
- **Remaining follow-through:** flight phase filtering and recipient unit-type discrimination still
  need to close important safety and realism gaps. See
  [ADR-006](../adr/adr-006-channel-assignment-rules.md),
  [ADR-007](../adr/adr-007-intent-routing-radio-gating.md),
  [../arch/audio-and-ptt.md](../arch/audio-and-ptt.md), and
  [../../crates/kiki-speech/vosk-intent-recognizer.md](../../crates/kiki-speech/vosk-intent-recognizer.md).

### VR-Native Operator Experience

- **Status:** `Complete`
- **Outcome:** Kiki should feel designed for VR-first use, with desktop acting as the setup
  and debugging surface rather than a required second cockpit.
- **Roadmap doc:** [vr-native-operator-experience.md](vr-native-operator-experience.md)
- **Owning docs:** [../../desktop/README.md](../../desktop/README.md),
  [../arch/ui-observability.md](../arch/ui-observability.md),
  [../arch/vr-system.md](../arch/vr-system.md), and
  [../adr/adr-014-vr-overlay-shm-multi-reader-protocol.md](../adr/adr-014-vr-overlay-shm-multi-reader-protocol.md).
- **Closeout note:** Protocol v4 multi-consumer transport is implemented and tested in CI.
  The remaining first-run onboarding scope is absorbed by the Desktop UI Setup mode
  ([desktop-ui-and-api-surface-reorganization.md](desktop-ui-and-api-surface-reorganization.md)).

### Provider-Backed Realtime Voice Path

- **Status:** `Active follow-through`
- **Outcome:** The xAI-backed realtime path already exists, but the broader provider transport,
  naming, tooling parity, and operability story still need follow-through before this capability is
  cleanly complete.
- **Roadmap doc:** [provider-backed-realtime-voice-path.md](provider-backed-realtime-voice-path.md)
- **Primary dependencies:** [../ipc/desktop-rio-audio.md](../ipc/desktop-rio-audio.md),
  [../ipc/core-rio.md](../ipc/core-rio.md), and
  [../arch/rio-boundary.md](../arch/rio-boundary.md).

### Release and Distribution Pipeline

- **Status:** `Planned`
- **Outcome:** Kiki can be built, versioned, and distributed to users through an automated pipeline
  so releases are reproducible and auditable.
- **Roadmap doc:** [release-and-distribution-pipeline.md](release-and-distribution-pipeline.md)
- **Quantified gaps:** No release CI workflow, no changelog, version numbers declared in 3 places
  independently, no code signing, and no Tauri updater configured. Dependency auditing now runs in
  CI, but release packaging and version governance remain open.
- **Primary references:** [../ci/pipeline-architecture.md](../ci/pipeline-architecture.md),
  [../tech-debt/no-cargo-release-profiles.md](../tech-debt/no-cargo-release-profiles.md).

### Telemetry Completeness and Source Quality

- **Status:** `Planned`
- **Outcome:** Expand the world-model baseline beyond the current telemetry coverage so slow
  systems and other still-missing fields become reliable inputs for voice, rules, and UX.
- **Roadmap doc:** [telemetry-completeness-and-source-quality.md](telemetry-completeness-and-source-quality.md)
- **Current boundary:** Group A telemetry publication is now complete, including `fuel.total_lbs`
  flowing through the V2 snapshot to the published API. The next major expansion is Group B slow
  systems such as electrical, hydraulics, caution lights, and similar gaps.
- **Primary references:** [ADR-008](../adr/adr-008-dcs-source-selection.md),
  [../arch/dcs-data-source-implementation.md](../arch/dcs-data-source-implementation.md),
  [../arch/vaicom-comms-model.md](../arch/vaicom-comms-model.md), and
  [ADR-015](../adr/adr-015-gauge-denormalization-tuning.md) (gauge calibration tooling
  improves source quality for expanded telemetry).

### Foundation and DCS Companion MVP

- **Status:** `Complete`
- **Outcome:** Kiki is a usable in-cockpit assistant for the F-14 with contract-defined Core-Rio
  boundaries, telemetry-aware assistance, tool execution, and the baseline runtime surfaces needed
  for real mission use.
- **Owning docs:** [../arch/overview.md](../arch/overview.md),
  [../ipc/core-rio.md](../ipc/core-rio.md), [../../contracts/](../../contracts/),
  [../specs/interaction-model.md](../specs/interaction-model.md), and
  [../arch/system-actions-flow.md](../arch/system-actions-flow.md).

### Comms and Role Integration Baseline

- **Status:** `Complete`
- **Outcome:** Kiki supports the current DCS communication baseline across radio recipients,
  mission-context discovery, Jester integration, and message feedback using the VAICOM-centered
  path that replaced the earlier custom-Lua-first plan.
- **Owning docs:** [../arch/vaicom-comms-model.md](../arch/vaicom-comms-model.md),
  [../ipc/vaicom-dcs-udp.md](../ipc/vaicom-dcs-udp.md),
  [../knowledge/vaicom-and-dcs.md](../knowledge/vaicom-and-dcs.md), and
  [ADR-007](../adr/adr-007-intent-routing-radio-gating.md).

### Multi-Aircraft Support

- **Status:** `Complete`
- **Outcome:** The per-aircraft data architecture is fully in place — per-aircraft definition files
  in `contracts/aircraft/`, externalized commands in `contracts/aircraft/f-14/commands.json`,
  aircraft-aware intent hierarchy in `contracts/intents/`, `AircraftDefinition` loader in
  `kiki-core`, device-ID-based TX mapping, and per-aircraft PTT bindings in user config. Adding a
  second aircraft type is now a data-driven exercise rather than an architectural fork.
- **Owning docs:** [ADR-009](../adr/adr-009-aircraft-data-architecture.md),
  [ADR-008 multi-aircraft concept](../adr/adr-008-dcs-source-selection.md#multi-aircraft-architecture-concept),
  [contracts/aircraft/](../../contracts/aircraft/), and [contracts/intents/](../../contracts/intents/).

### Desktop UI and API Surface Reorganization

- **Status:** `Planned`
- **Outcome:** Reorganize the desktop UI from data-category views into pilot-workflow
  modes (Setup, Flying, Review), and split the monolithic state push into domain-scoped
  event channels so each UI surface subscribes only to the data it needs.
- **Roadmap doc:**
  [desktop-ui-and-api-surface-reorganization.md](desktop-ui-and-api-surface-reorganization.md)
- **Current investigation:** complete — 53 Tauri commands, 13 event channels, 11 views,
  and 4 stores inventoried with structural issues documented.
- **Primary references:** [../arch/ui-observability.md](../arch/ui-observability.md),
  [../../desktop/README.md](../../desktop/README.md), and
  [ADR-015](../adr/adr-015-gauge-denormalization-tuning.md) (gauge tooling).

### Pluggable Platform Architecture

- **Status:** `Exploratory`
- **Outcome:** Transform Kiki from a DCS-specific voice companion into a pluggable platform where
  applications (DCS, music, racing sims) and renderers (VR overlay, 3D avatar) are composable
  plugins that can run locally or on remote machines. The strongest concrete driver is cross-platform
  split deployment: brain on macOS, DCS/VR on Windows.
- **Roadmap doc:**
  [pluggable-platform-architecture.md](pluggable-platform-architecture.md)
- **Architecture RFC:**
  [../arch/plugin-architecture-rfc.md](../arch/plugin-architecture-rfc.md)
- **Key prerequisite:** ~~api-worldmodel-coupling tech debt~~ **RESOLVED**
  (2026-03-31). Phase 0 gate is clear.
- **Next step:** Foundation work (Waves 0–1) is sequenced before Phase 0.5
  typed relay (`kiki-relay` + `kiki-transport`) for macOS/Windows split. Full
  plugin traits deferred until second use case arrives. See
  [Delivery Sequencing](#delivery-sequencing).

## Delivery Sequencing

Current delivery is organized in waves based on dependency ordering and risk reduction.
The [maturity profile](../project-maturity-profile.md) identifies Voice Safety (2.6/5) and
CI/CD (2.8/5) as the only sub-3.0 perspectives (on a 1–5 scale where 3.0 is the minimum
operational baseline). These floors are addressed before new feature scope.

**Wave 0 — Safety and release foundations.** Close follow-through gaps and operational
defects: xAI Realtime reconnection, voice confidence gating, carrier-vs-ATC recipient
fix, and provider voice cleanup. These are prerequisites that de-risk everything after.

**Wave 1 — Backend foundations (linearized: tech debt → gauge DX → event model).**
Three sequential phases, each clearing the path for the next. First, resolve data pipeline
tech debt ([dual snapshot elimination](../tech-debt/dual-snapshot-in-runtime.md),
[subscription catalog reconnection](../tech-debt/subscription-catalog-disconnected.md)) so
the event model builds on a single authoritative write path rather than the current redundant
extraction. Then, deliver gauge denormalization tuning infrastructure
([ADR-015](../adr/adr-015-gauge-denormalization-tuning.md) — runtime-loadable LUTs and
standalone CLI tooling), which is self-contained in `kiki-dcs` and does not depend on the
event model. Finally, build the domain-scoped event model: contract schemas, backend event
emission alongside the existing `world-model-changed`, unified voice-session channel
(merging the current four fragmented voice event channels into a single discriminated union),
hydration commands, and frontend store restructuring (including extraction of the
reconnection state machine into a dedicated store that manages connection lifecycle and gates
all domain stores).
Domain event payloads are designed aware of the plugin architecture's `plugins.dcs.*`
namespace ([RFC § 11](../arch/plugin-architecture-rfc.md#11-unifiedstate-schema-evolution))
but implemented independently.

**Wave 2 — Cross-platform deployment.** Plugin Phase 0.5 typed relay (`kiki-transport` +
`kiki-relay`) for macOS/Windows split. The relay transports raw source data at the ingest
layer; the platform derives domain events from WorldModel. The relay builds on a clean data
layer from Wave 1.

**Wave 3 — Frontend and remaining follow-through.** Desktop mode layout (Flying, Setup,
Review composite views), flight-phase intent filtering, and legacy event deprecation. Wave 3
depends on the Wave 1 event model (composite views consume domain events), not on the Wave 2
relay — these can overlap if bandwidth permits.

**Backlog.** Desktop Review mode, Telemetry Group B expansion, plugin full traits (when
second use case arrives), release pipeline maturation, xAI tool catalog expansion.

## Future Direction

These matter for long-term direction but are not yet committed as active roadmap items.

### Other Uncommitted Ideas

- **Multiplayer safety** - DCS Lua export has MP permission gates; a multiplayer-safe mode needs
  explicit awareness of which data is available in each context.
- **Map-aware ATC filtering** - Restrict ATC grammar to the current or nearest airfield based on
  DCS telemetry. See [vosk future work](../../crates/kiki-speech/vosk-intent-recognizer.md#future-work).
- **Configurable theme presets** - `theme_preset` exists in VR settings, but only the default
  preset is supported end to end.

## How This Folder Works

- `README.md` is the roadmap index: the full set of major roadmap items, their statuses, and the
  small set of future directions that still affect planning.
- Each active or genuinely planned roadmap item should have one doc in `docs/roadmap/` using the
  [roadmap item template](../guidelines/roadmap-item-template.md).
- Completed roadmap items stay visible here as project-level progress markers, but their durable
  conclusions belong in owning docs rather than in stale standalone roadmap files.
- Reports, architecture deep dives, code sketches, and issue-by-issue delivery detail do not live
  in `docs/roadmap/`.

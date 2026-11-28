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
  [ADR-005](../adr/headless-core-composition.md).
- The common macOS implementation of Kiki Frontend and Kiki DCS Integration is complete.
  It delivers the shared Frontend shell, standalone and embedded Integration settings,
  portable lifecycle and settings migration, and two-process local administration on macOS.
  See the [application roles and lifecycle specification](../specs/application-roles-and-lifecycle.md)
  and the [Integration administration IPC guide](../ipc/integration-admin.md).

## Roadmap Item Inventory

This inventory groups target outcomes; its order does not set delivery priority.
[Delivery Sequencing](#delivery-sequencing) owns the current General-first order.
Foundation and structural-health work blocks a delivery only when a concrete
dependency is identified.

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
- **Closeout note:** Workspace tests, contract validation, generated Rio state types, stream-frame
  schema constraints, cross-language fixtures, and speech integration tests are now covered by the
  validation path.

### Operational Infrastructure Maturity

- **Status:** `Complete`
- **Outcome:** Bring logging, network security, health reporting, and runtime observability to
  production grade across both Rust and TypeScript sides so the system can be operated and diagnosed
  under real conditions.
- **Roadmap doc:** [operational-infrastructure-maturity.md](operational-infrastructure-maturity.md)
- **Owning docs:** [../arch/overview.md](../arch/overview.md),
  [../ipc/core-rio.md](../ipc/core-rio.md),
  [../arch/rio-boundary.md](../arch/rio-boundary.md), and
  [../adr/ipc-authentication.md](../adr/ipc-authentication.md).
- **Closeout note:** Structured logging, loopback-default binding, dependency auditing, IPC auth,
  and `/health` subsystem readiness live in their owning architecture, IPC, and module docs.

### Natural and Low-Latency Voice Control

- **Status:** `Active follow-through`
- **Outcome:** Pilots can use natural phrasing and still get low-latency, dependable control for
  time-critical radio and system interactions.
- **Roadmap doc:** [natural-and-low-latency-voice-control.md](natural-and-low-latency-voice-control.md)
- **Current baseline:** local speech handling, structured command parsing, parameterized grammar
  swap, dynamic radio grammar, and the two-lane local-versus-agent model are already in place.
- **Remaining follow-through:** flight phase filtering still needs to close an important safety
  gap. See
  [ADR-006](../adr/channel-assignment-rules.md),
  [ADR-007](../adr/intent-routing-radio-gating.md),
  [../arch/audio-and-ptt.md](../arch/audio-and-ptt.md), and
  [../../crates/kiki-speech/vosk-intent-recognizer.md](../../crates/kiki-speech/vosk-intent-recognizer.md).

### VR-Native Operator Experience

- **Status:** `Complete`
- **Outcome:** Kiki is designed for VR-first use, with desktop acting as the setup and
  debugging surface rather than a required second cockpit.
- **Roadmap doc:** [vr-native-operator-experience.md](vr-native-operator-experience.md)
- **Owning docs:** [../../desktop/README.md](../../desktop/README.md),
  [../arch/ui-observability.md](../arch/ui-observability.md),
  [../ipc/vr-overlay-shmem.md](../ipc/vr-overlay-shmem.md),
  [../adr/vr-overlay-shared-memory-protocol.md](../adr/vr-overlay-shared-memory-protocol.md),
  and [../../crates/kiki-vr-compositor/architecture.md](../../crates/kiki-vr-compositor/architecture.md).
- **Closeout note:** Protocol v4 transport is owned by the ADR, IPC, and compositor docs.
  The remaining first-run onboarding scope is absorbed by the Desktop UI Setup mode
  ([desktop-ui-and-api-surface-reorganization.md](desktop-ui-and-api-surface-reorganization.md)).

### Provider-Backed Realtime Voice Path

- **Status:** `Active follow-through`
- **Current baseline:** Rio-owned direct OpenAI WebSocket integration, the private native gateway,
  independent Rust/Tauri client mode, local PTT, measured playback and bounded observed outcomes
  are shipped. Offline actual-peer verification and the scoped first-Mac physical journey with
  simulated Core are recorded in the [native-client spec](../specs/native-client-voice-session.md#qualification-record-2026-10-05).
- **Remaining follow-through:** protected Mac Rio/client ↔ Windows Core/DCS deployment, real DCS
  effects, sustained use and device recovery, declared platform parity and broader tool coverage.
  Arbitrary-network, broader headset/echo and acoustic latency evidence remain limited.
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
- **Current boundary:** Group A telemetry publication is now complete, including fuel quantities
  (`lua.fuel_internal_kg`, `lua.fuel_external_kg`) flowing through the V2 snapshot to the published API. The next major expansion is Group B slow
  systems such as electrical, hydraulics, caution lights, and similar gaps.
- **Primary references:** [ADR-008](../adr/dcs-source-selection.md),
  [../arch/dcs-data-source-implementation.md](../arch/dcs-data-source-implementation.md),
  [../arch/vaicom-comms-model.md](../arch/vaicom-comms-model.md), and
  [ADR-015](../adr/gauge-denormalization-tuning.md) (gauge calibration tooling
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
  [ADR-007](../adr/intent-routing-radio-gating.md).

### Multi-Aircraft Support

- **Status:** `Active follow-through`
- **Outcome:** The per-aircraft data architecture is in place: per-aircraft definition files in
  `contracts/aircraft/`, externalized commands in `contracts/aircraft/f-14/commands.json`,
  aircraft-aware intent hierarchy in `contracts/intents/`, `AircraftDefinition` loader in
  `kiki-core`, device-ID-based TX mapping, and per-aircraft PTT bindings in user config.
- **Remaining follow-through:** runtime aircraft selection still starts from a hardcoded F-14B
  control-load path. See
  [hardcoded-aircraft-and-json-path.md](../tech-debt/hardcoded-aircraft-and-json-path.md).
- **Owning docs:** [ADR-009](../adr/aircraft-data-architecture.md),
  [ADR-008 multi-aircraft concept](../adr/dcs-source-selection.md#multi-aircraft-architecture-concept),
  [contracts/aircraft/](../../contracts/aircraft/), and [contracts/intents/](../../contracts/intents/).

### Desktop UI and API Surface Reorganization

- **Status:** `Active follow-through`
- **Outcome:** Reorganize the desktop UI from data-category views into pilot-workflow
  modes (Setup, Flying, Review), now that domain-scoped events, hydration, and split stores are in
  place.
- **Roadmap doc:**
  [desktop-ui-and-api-surface-reorganization.md](desktop-ui-and-api-surface-reorganization.md)
- **Remaining follow-through:** mode-based navigation, composite pilot views, dev-mode gating, and
  legacy event compatibility cleanup.
- **Primary references:** [../arch/ui-observability.md](../arch/ui-observability.md),
  [../../desktop/README.md](../../desktop/README.md), and
  [ADR-015](../adr/gauge-denormalization-tuning.md) (gauge tooling).

### Activity and Capability Platform

- **Status:** `Complete`
- **Outcome:** Mac-local General conversation, local military/naval Radio Training
  for the F-14 audience, and foreground iOS client access over a trusted LAN.
- **Owning docs:** [General voice chat](../specs/general-voice-chat.md),
  [Radio Training](../specs/radio-training.md#release-qualification),
  [remote voice](../specs/remote-client-voice-session.md), and the
  [remote client qualification](../ipc/remote-client.md#verification-and-qualification).
- **Closeout:** The accepted delivery outcomes are qualified within the recorded
  device, route and network limits. Wider headset coverage, sustained-use and
  public-network hardening are not part of this baseline.
- **Roadmap doc:** [pluggable-platform-architecture.md](pluggable-platform-architecture.md)
- **Decision:** [Activity and Capability Authorization](../adr/activity-capability-and-client-boundaries.md)

### Kiki Rio voice migration and shared service

- **Status:** `Active`
- **Current baseline:** The standalone v3 service completes a keyless loopback
  exchange. The existing v2 service still serves both product clients.
- **Remaining delivery:** Qualify providers and migrate both apps before
  selecting v3 by default. Paired clients, shared activities and device-provided
  commands follow in the shared-service release.
- **Roadmap doc:** [Kiki Rio delivery](kiki-rio.md).

## Delivery Sequencing

### Pilot outcomes for the next version

| Goal | What the pilot can do | Delivery owner |
| --- | --- | --- |
| Fly in VR with Integration alone | Configure cockpit devices and bindings on the DCS PC. In VR, start and end a Rio conversation, use local shortcuts and ask for flight status with Frontend closed. | [Desktop UI transition](desktop-ui-and-api-surface-reorganization.md) and [voice migration](kiki-rio.md) |
| Personalize the conversation | Save a User Profile and AI Persona for General Conversation and DCS in each app. | [Client prompt delivery](kiki-rio.md#voice-migration) |
| Use Kiki across devices | Run Rio on Windows or Mac, join from Mac, Windows or iOS on the same LAN, and explicitly move voice while keeping the conversation. | [Shared conversation](../specs/shared-rio-conversation.md) |
| Choose an activity | Keep General Conversation available, enter DCS or Flight Training, and review a completed Fallon drill. Use local NVIDIA-accelerated Training speech on Windows. | [Activities](../specs/shared-rio-conversation.md#conversation-voice-and-activities) and [platform qualification](kiki-rio.md#shared-service) |
| Extend Kiki with personal commands | Invoke a built-in action, keyboard shortcut or saved program on its providing device and receive the result in the conversation. | [Device commands](../specs/shared-rio-conversation.md#status-queries-and-custom-commands) |

A future 3D Avatar module can render video for a viewer. Rio would coordinate
WebRTC signaling while the renderer sends video to the viewing client.
Opening or losing the video leaves voice on the selected device.

Recognition latency, telemetry source quality, multi-aircraft support and
release distribution retain their own roadmap scope.

### Implementation sequence

The [Kiki Rio delivery roadmap](kiki-rio.md) builds on the verified keyless v3 exchange.
Implement live provider conversations, migrate Integration, then migrate
Frontend. Switch the default after both clients pass their supported voice
checks. Paired multi-client operation follows that cutover. The development
sequence does not constrain the order in which users install updates.

Mac-local General, the first local naval Radio Training drill, and foreground
iOS access over a trusted LAN are qualified. The shared TCP path includes Mac
protocol conformance, physical voice journeys, and explicit recovery; the
[remote client guide](../ipc/remote-client.md#verification-and-qualification)
owns the configuration and limits. This completes the General → Training → remote
iOS sequence. Native conversation UI improvements remain separate follow-through
in [#353](https://github.com/ryumiel/kiki/issues/353). Existing DCS, safety,
foundation and release work remain separate outcomes.

**Safety and cleanup.** The delivered baseline includes speech confidence gating,
Rio connection recovery, and defensive runtime input checks. Desktop and Rio dependency
audits pass at the existing moderate threshold. Foundations can proceed from this baseline;
flight-phase filtering and provider qualification remain follow-through in their owning
roadmap items above.

**Foundations (linearized: tech debt → gauge DX → event model).** Three sequential
phases, each clearing the path for the next. First, resolve data pipeline tech debt
([dual snapshot eliminated — ADR-018](../adr/bios-telemetry-state-ownership.md) and subscription
catalog reconnection covered by the data-plane docs) so the event model builds on a single
authoritative write path. Then, deliver gauge denormalization tuning infrastructure
([ADR-015](../adr/gauge-denormalization-tuning.md) — runtime-loadable LUTs and standalone
CLI tooling), which is self-contained in `kiki-dcs` and does not depend on the event model.
Finally, finish desktop follow-through on top of the domain-scoped event model: mode-based layout,
dev-mode gating, and legacy compatibility cleanup.
Domain event payloads follow the current [UI signal model](../arch/ui-observability.md).
No speculative plugin namespace migration is a prerequisite.

**Provider-backed cross-platform voice.** The Rio-owned OpenAI WebSocket adapter and
independent Rust/Tauri client journey on one Mac with simulated Core are shipped,
including scoped physical qualification. DCS-free General also has its separate
scoped same-Mac qualification, and the first local Training drill is qualified.
The Mac remote TCP and scoped iOS LAN baselines are qualified as described above.
Protected Mac Rio/Kiki desktop with Windows
Core/DCS, explicit external Rio ownership, sustained use, device recovery, and
platform parity remain DCS follow-through rather than prerequisites for General. Airbridge changes are not a delivery dependency. See the
[provider roadmap](provider-backed-realtime-voice-path.md) for delivery gates. Existing
Windows/local/Grok operation remains available; the Mac client does not imply Windows
OpenAI parity or change its default.

**Frontend and DCS Integration transition.** The shared macOS baseline completes milestone A.
Windows integration (B) is complete: separate application launch targets, existing-install
migration, real runtime and temporary-settings bindings, and tray-independent lifecycle controls.
[Windows lifecycle verification](https://github.com/ryumiel/kiki/issues/528) records real tray
and device observations separately from software and fixture results. SteamVR virtual-HMD
software qualification remains in [the software follow-up](https://github.com/ryumiel/kiki/issues/614).
The [accepted B follow-up](https://github.com/ryumiel/kiki/issues/620) combines physical-runtime
VR View composition, intentional changes and headset-demo continuity with ordinary-content
preservation tests and the software follow-up's ordinary-overlay continuity evidence, each with
its original attribution. Native retirement and state restoration were confirmed separately.
This accepted evidence does not establish a separate ordinary-overlay physical observation,
through-lens optical quality or subjective tracking quality.
The [Windows cockpit closeout](https://github.com/ryumiel/kiki/issues/529)
records the accepted DCS parity baseline.

[Kiki desktop — Integration settings ownership](https://github.com/ryumiel/kiki/milestone/9)
establishes Integration as the only desktop app that edits cockpit settings.
Frontend retains its preferences, Rio conversation controls and passive
observation. The settings boundary covers both current commands and legacy
Frontend requests over local administration. The desktop apps retain the
existing Rio service. [Desktop settings ownership](https://github.com/ryumiel/kiki/issues/531)

A separate [macOS window-focus observation](https://github.com/ryumiel/kiki/issues/530)
needs an unlocked desktop. Record which existing window gets focus on activation,
Show and duplicate launch. Voice and lifecycle changes own the physical iPhone
regressions they affect. See the [macOS lifecycle evidence](../getting-started.md#macos-frontend-and-integration-lifecycle)
and [platform qualification scope](../getting-started.md#platform-qualification-scope).

**Desktop UI redesign and remaining follow-through.** Desktop mode layout (Flying, Setup, Review
composite views), flight-phase intent filtering, and legacy event deprecation. This depends
on the foundations event model (composite views consume domain events), not on cross-platform
deployment — these can overlap if bandwidth permits.

**Backlog.** Desktop Review mode, Telemetry Group B expansion, release pipeline
maturation, xAI tool catalog expansion.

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

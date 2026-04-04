# Pluggable Platform Architecture Roadmap

> **Status:** Exploratory
> **Affected areas:** `kiki-core`, `kiki-runtime`, `kiki-dcs`, `kiki-api`, `kiki-speech`, `kiki-vr`

## Goal

Transform Kiki from a DCS-specific voice companion into a pluggable voice companion
platform where applications (DCS, music players, racing sims, debrief tools) and
renderers (VR overlay, 3D avatar, desktop HUD) are composable plugins that can run
locally or on remote machines.

## Why This Is A Roadmap Item

This work affects nearly every crate boundary in the workspace. It redefines what
`kiki-core` owns, how `kiki-runtime` assembles subsystems, and how the audio/speech
pipeline discovers what it can do. It must be shaped carefully before committing to
delivery, and it spans many PRs across multiple crates.

The strongest concrete driver is **cross-platform deployment**: DCS and VR hardware
live on Windows, but the recognition engine, AI service, and desktop UI could run on
macOS or Linux. A pluggable architecture makes the plugin boundary the network
boundary, enabling split-machine deployment as a natural consequence rather than a
bespoke relay protocol.

## Current Status

Kiki is a working DCS World voice companion for the F-14 Tomcat. The domain logic in
`kiki-core` is conceptually generic in places (checklists, overlays, transcripts, rule
engine) but practically DCS-bound in others (aircraft definitions, intent catalog with
VAICOM execution metadata, closed `RecipientClass` enum, F-14-specific
`ContextSnapshotV2`). The `ToolBridge` uses hardcoded intent-prefix dispatching.

The `kiki-api::WorldModel` coupling to `kiki-dcs` was **resolved on 2026-03-31** —
`WorldModel` now accepts `kiki-core` abstract types (`LuaSnapshot`, `VaicomSnapshot`,
`BiosMemorySource` trait) and `kiki-dcs` is dev-dependency only in `kiki-api`.

No non-DCS integration exists today. No second aircraft has been added despite the
multi-aircraft data architecture being declared complete.

**Next step:** Foundation work (data pipeline tech debt, gauge DX tooling, domain-scoped
event model) is sequenced before Phase 0.5. The typed relay builds on a cleaner data
layer. See [roadmap README](README.md#delivery-sequencing) for delivery wave ordering and
[RFC section 9](../arch/plugin-architecture-rfc.md#9-delivery-strategy) for Phase 0.5
design.

## Pilot-Visible Outcomes

- **Cross-platform Kiki**: run the brain (recognition, AI, UI) on macOS while DCS and
  VR run on a Windows machine, connected over the local network.
- **Multi-application sessions**: control music playback while flying in DCS, or review
  a TacView debrief with voice commands, without rebuilding or reconfiguring.
- **New application domains**: racing sim spotter, non-VR game integration, 3D avatar
  rendering for Rio, each added as independent plugins without core changes.

## Technical Enablers

See [../arch/plugin-architecture-rfc.md](../arch/plugin-architecture-rfc.md) for the
full architectural exploration. The major capabilities that must exist:

1. **Plugin trait system** -- `AppPlugin` (context + intents + execution) and
   `RenderPlugin` (feedback rendering) traits in `kiki-core` with a `PluginRegistry`
   for lifecycle management.
2. **Decoupled kiki-core** -- DCS-specific logic (aircraft, comms routing, VAICOM
   execution metadata, F-14 context model) extracted from `kiki-core` into `kiki-dcs`
   as the first `AppPlugin` implementation.
3. **Extensible intent and recipient model** -- `RecipientClass` becomes an open,
   plugin-contributed registry rather than a closed enum. Intent definitions split
   recognition data (phrases, routing) from execution metadata (VAICOM IDs, device
   commands).
4. **Generic context bus** -- `WorldModel` decoupled from `kiki-dcs` types. Plugins
   publish typed context through a shared bus; the platform aggregates and serializes
   for consumers (Rio, API, UI).
5. **Remote plugin transport** -- `RemoteAppPlugin` and `RemoteRenderPlugin` proxies
   that bridge the plugin traits over WebSocket, enabling split-machine deployment.
6. **Flexible audio topology** -- Audio capture and playback sources configurable as
   local (macOS mic) or remote (VR headset mic on Windows), reusing the existing audio
   WebSocket protocol.

## Key Risks / Unknowns

- **Premature generalization**: the project has exactly one application domain (DCS)
  and one aircraft (F-14). Abstracting before proving the boundaries with a second
  concrete integration risks designing traits that do not fit real use cases. This is
  the primary risk and the reason the status is Exploratory.
- **Speech pipeline adaptation**: the grammar/recognition system partitions by
  `RecipientClass`. Multi-plugin grammar composition introduces collision and
  disambiguation challenges. The Vosk recognizer requires all phrases at session start;
  dynamic grammar changes require recognizer re-initialization.
- ~~**`kiki-api::WorldModel` coupling**~~ **RESOLVED (2026-03-31)**: the `WorldModel`
  now accepts `kiki_core` abstract types (`LuaSnapshot`, `VaicomSnapshot`,
  `BiosMemorySource` trait). `kiki-dcs` is dev-dependency only in `kiki-api`.
- **Complexity cost**: plugin indirection adds dynamic dispatch, serialization
  boundaries, and debugging difficulty. The current codebase benefits from typed,
  direct access patterns.
- **Network latency for audio**: when audio hardware is remote (VR headset on Windows),
  audio must stream over the network to the recognition engine. At ~48 KB/s (24kHz
  PCM16) this is low bandwidth, but adds latency to the recognition path.

## Dependencies

- ~~api-worldmodel-coupling tech debt~~ **RESOLVED (2026-03-31)** -- was the only hard
  sequential prerequisite; resolved by removing `kiki-dcs` production dependency from
  `kiki-api`
- [code-driven-rule-engine tech debt](../tech-debt/code-driven-rule-engine.md) --
  beneficial but not a hard gate; can proceed concurrently
- [ADR-005 Headless Core Mode](../adr/adr-005-headless-core-mode.md) -- established
  the kiki-core independence invariant that this work extends
- [ADR-009 Aircraft Data Architecture](../adr/adr-009-aircraft-data-architecture.md)
  -- the multi-aircraft data model is the starting point for plugin-contributed vehicle
  definitions; adding a second aircraft can proceed concurrently as independent
  validation
- [ADR-013 Dedicated Audio WebSocket](../adr/adr-013-dedicated-audio-websocket.md) --
  the two-connection pattern (control + audio) that the plugin transport must follow
- [Plugin Architecture RFC](../arch/plugin-architecture-rfc.md) -- the full
  architectural exploration document

## Exit Criteria

1. `kiki-core` contains zero DCS-specific imports, types, or constants.
2. DCS support is delivered entirely through a `kiki-dcs` crate implementing the plugin
   traits, with no behavioral regression.
3. At least one non-DCS `AppPlugin` runs in production (even a minimal one like music
   control or a training/practice mode).
4. The system runs across two machines (macOS brain + Windows DCS/VR) using the remote
   plugin transport.
5. The plugin traits, wire protocol, and context bus are documented in `contracts/` and
   `docs/ipc/`.

## Non-Goals

- Dynamic plugin loading at runtime (`.so`/`.dll` hot-reload). Plugins are statically
  linked workspace crates, selected by feature flags or binary target.
- A third-party plugin marketplace or SDK. The plugin traits are an internal
  architecture boundary, not a public API.
- Replacing Rio's role as the AI conversation layer. Non-sim integrations (music,
  TacView) may route through Rio tool calls rather than implementing full `AppPlugin`
  traits.
- Completing all listed application plugins (music, racing, avatar, TacView). This
  roadmap item succeeds when the platform supports plugins; individual plugins are
  separate efforts.

## Closeout Rule

When complete, durable architectural results move to `docs/arch/plugin-architecture.md`
(graduating from the RFC), relevant ADRs, and updated `contracts/`. This roadmap file
is then deleted and a completion note is added to the roadmap README.

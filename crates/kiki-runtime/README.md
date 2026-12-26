# kiki-runtime

## Purpose

`kiki-runtime` owns the reusable runtime services shared by the desktop launcher and the headless binary. It contains `CoreRuntime`, audio capture and mixing, PTT handling, speech wiring, Voice v4 integration, settings, process supervision, and runtime event sinks without taking a dependency on Tauri.

This crate exists so `kiki-desktop` and `kiki-headless` can share one runtime layer while `kiki-core` remains a lower layer. See [ADR-005](../../docs/adr/headless-core-composition.md) for the boundary rationale and [docs/arch/overview.md](../../docs/arch/overview.md) for the system view.

## Public API / Entry Points

- `runtime::CoreRuntime` and `runtime::CoreRuntimeConfig` — core orchestration, DCS task scheduling, and transport startup.
- `runtime::RuntimeHandles` — task handles and shared state returned when the runtime starts.
- `wiring::RuntimeWiring` — Tauri-free subsystem construction shared by desktop and headless.
- `application::integration::IntegrationHost::admit` — production registration
  of the platform's audio, VR preview and gamepad settings adapters before
  guarded admission. The desktop bootstrap uses this path;
  `admit_with_settings_adapters` retains explicit injected-adapter semantics.
- `application::integration::IntegrationHost::start` — guarded Integration
  startup with Desktop event adapters. See [staged startup](architecture.md#1-staged-startup-via-runtimewiring)
  for how startup and restart obtain network settings.
- `application::HeadlessApplication` — normal headless startup, readiness, and aggregate retirement.
- `RuntimeWiring::desktop_audio_lifecycle` — Desktop capture and output admission,
  serialized output replacement, and a shared confirmed retirement result.
- `event_bus::RuntimeEventBus` — runtime event sink abstraction.
- `events::{ConnectivitySnapshot, FlightContextSnapshot, build_*_snapshot}` — runtime-owned snapshot builders for the domain-scoped event channels (`connectivity-changed`, `comms-changed`, `flight-context-changed`) and matching desktop hydration commands; `kiki-desktop` converts them into ts-rs-derived owned wire payloads per [ADR-020](../../docs/adr/contract-source-of-truth.md).
- `ux_events::UxEventSink` — UI event abstraction for desktop and headless integrations.
- `headless::NullUxEventSink` — no-op UX sink for headless mode.

### Cross-crate facade

`kiki-runtime` re-exports `CommsResponseData` and `SourceStatusResponse` from `kiki-api` so `kiki-desktop` references them as `kiki_runtime::…` rather than depending directly on `kiki-api`. This keeps the Tauri layer off a `kiki-api` direct dep per [ADR-020](../../docs/adr/contract-source-of-truth.md).

## Configuration authority

[`configuration::ConfigurationOwner`](src/configuration.rs) owns runtime settings,
per-aircraft bindings and registered environment/legacy-secret changes. Runtime
wiring retains one shared owner acquired before subsystem allocation; headless
and CLI runtime use the same custody. Native settings commands access the active
owner rather than constructing one on observation. Explicit offline tools acquire
the same root lock without starting DCS; contention never falls back to direct
writes. Domain validation and revision admission precede atomic replacement;
admission remains held through live application and outcome publication. The
handler read guard fences live application against retirement. `observe()`
registers a bounded change receiver and application-state snapshot under owner
serialization; source incarnation/revision fence callbacks, and lag requires a
fresh observation.
Settings/PTT/env helpers are not
alternative production mutation APIs.

Automatic PTT context activation reobserves the resource inside owner admission
and shares admission with editor commits. A detached load never overwrites a newer
applied revision. A persisted aircraft document must commit before activation.
For temporary startup bindings after a seed failure, see the
[settings behavior specification](../../docs/specs/application-roles-and-lifecycle.md#settings-implementation-and-recovery).
Activating missing global defaults does not write them and reports persistence as unattempted.
Physical press admission and binding replacement share the PTT lock; release uses
the admitted button identity.

`prepare_migration()` validates v3 settings and recovery evidence and migrates
eligible aircraft bindings.
See [settings implementation and recovery](../../docs/specs/application-roles-and-lifecycle.md#settings-implementation-and-recovery)
for its persisted outcomes and repair semantics.

The optional `typegen` feature derives actual Settings/PTT/configuration DTOs for
the existing desktop ts-rs pipeline. [`APP-02`](../../docs/specs/application-roles-and-lifecycle.md#app-02--one-configuration-authority)
owns observable semantics, formats, credential custody and unsafe downgrade;
[local administration](../../docs/ipc/integration-admin.md) owns wire mapping.
Focused owner tests run with `cargo test -p kiki-runtime --no-default-features configuration`.

## Key Subsystems

Temporary settings adapters implement `application::settings_session::TemporaryDevice`.
Its `start(TemporaryActivation)` receives a cloneable owner-controlled fence.
Carry it into queued commands or blocking workers and call `activate` at the
actual final native activation/publication. The closure must be short and
synchronous: no native acquisition, queue wait, join, owner API call or fence reentry.
Revocation and successful completion close all clones; an expired lease cannot
activate or renew. Native allocation and cleanup retain their existing custody
outside this critical section. A timeout bounds observation, not worker lifetime.
When a backend exposes only activation command submission, the fence orders
submission; it cannot retract accepted private commands or prove physical start.
Keep native custody and the endpoint claim through stream release and worker join.
The Windows preview adapter allocates its suspended child first and fences only
the final resume. See [temporary resources](../../docs/ipc/integration-admin.md#temporary-resources-and-lifecycle)
for the owning lifecycle contract. Focused in-process checks run with
`cargo test -p kiki-runtime --no-default-features --lib application::settings_session::lease_tests`.

- `audio/` — capture, mixer, codecs, sound effects, and null audio implementations.
  Its Windows `capture_test` adapter owns a separate settings input stream and
  admission claim inside a retained blocking worker. Only RMS/peak scalars leave
  its callback; cleanup confirms native stream release and worker join before
  releasing the claim. It does not use the flight capture or speech pipeline.
- `ptt/` — PTT handler, joystick listener, event loop, channel resolution, per-aircraft binding store, and earcon feedback events.
- `ptt/event_loop/direct.rs` — Voice v4 input admission, streaming and buffered radio handoff.
- `runtime/` — `CoreRuntime`, HTTP and WebSocket serving, telemetry ingestion, and VAICOM/DCS task orchestration.
  [Shared startup](src/runtime/startup.rs) assembles Core tasks for all hosts.
  [CLI supervision](src/runtime/cli.rs) owns standalone readiness and shutdown.
- `settings.rs` — settings I/O, `VrSettingsCompat`, and persisted runtime configuration.
- `supervisor/` — external process lifecycle and health management.
- `wiring.rs` — subsystem assembly, staged startup, and watcher tasks.
- `application.rs` — headless admission fence, startup result, and shared Quit observation.

`CoreRuntime` owns checklist action execution after Core-Rio request validation. It uses current observed DCS-BIOS values plus existing DCS freshness to evaluate the landing gear predicate. When the existing connectivity window expires, it clears receipt provenance before parsing resumed traffic while preserving the cockpit memory snapshot; only complete frames received after reconnection can restore checklist evidence. It reconciles each checklist episode from evaluated telemetry or an accepted action's current phase. Checklist actions never issue a DCS command.

[Integration feedback](src/live_feedback.rs) uses the engine state and operation result to publish a dedicated checklist widget and any evidence warning. Windows Integration and headless share the [VR output path](../../docs/arch/vr-system.md#8-overlay-channel-ownership).

## Headless audio lifetime

Headless capture and the startup mixer check the application owner's admission
before stream construction and before calling CPAL's explicit start operation.
Some native backends start the device during construction, so the input callback
discards samples and the output callback produces silence until the owner
admits the stream. If Quit wins during acquisition, the adapter releases the
late stream and joins its drain. The headless owner retains the acquired mixer
through partial startup and includes capture and mixer drain joins in the
retirement result. On macOS, headless adapters ask CPAL to stop the device
explicitly so an AudioUnit stop error counts as incomplete retirement. They
still release the stream and join the drain. CPAL hides the native disposal
status.

## Features and Boundaries

- Default features: `audio-hardware`, `gamepad`, `vosk-recognition`.
- `audio-hardware` gates native audio dependencies (`cpal`, `rubato`, `opusic-c`, `ogg`).
- `gamepad` gates joystick support via `gilrs`.
- Windows-only VR integration depends on `kiki-vr`; non-Windows builds keep the same runtime surface without that dependency.
- `kiki-core` never depends on `kiki-runtime`; the dependency direction is one-way from launcher/headless into runtime into core.

## Error Boundaries

- Interior runtime and wiring paths use typed errors; `RuntimeWiring` and related setup surfaces do not use `Result<_, String>`.
- `runtime::run()` intentionally erases to `Box<dyn std::error::Error>` only at the process entrypoint because the binary just reports startup or shutdown failure and exits.
- `AudioPlaybackSink::write_samples()` intentionally keeps `Box<dyn std::error::Error>` at the trait-object seam so heterogeneous playback sinks can share one callback signature without pushing sink-specific error enums through the runtime surface.

## Verification

```powershell
cargo build -p kiki-runtime
cargo test -p kiki-runtime
cargo check -p kiki-runtime --no-default-features
```

## Related Docs

- [architecture.md](architecture.md)
- [audio-mixer.md](audio-mixer.md)
- [tests/README.md](tests/README.md)
- [docs/arch/overview.md](../../docs/arch/overview.md)
- [docs/adr/headless-core-composition.md](../../docs/adr/headless-core-composition.md)
- [crates/kiki-desktop/src/README.md](../kiki-desktop/src/README.md)
- [crates/kiki-headless/src/main.rs](../kiki-headless/src/main.rs)

### Desktop audio retirement

Desktop Quit closes Runtime's capture and output admission before waiting.
Runtime serializes output replacement with cleanup and keeps native constructors
outside the admission decision. A replacement that loses admission is stopped
without publishing its mixer or sound effects. Runtime joins both capture and
output drains and retains cleanup through observer timeout or cancellation.

On macOS, CPAL's explicit pause reports the synchronous native stream stop
result. CPAL keeps the native disposal result internal. On other platforms,
Runtime observes stream disposal without a Rust unwind and drain completion.

# ADR-005: Headless Core Mode via jarvis-platform Crate Extraction

**Status:** Accepted
**Date:** 2026-03-06

## Decision

Extract runtime services (audio, PTT, speech pipeline, bridge, settings, supervisor, wiring) from the `launcher` crate into a new `jarvis-platform` crate with feature-gated hardware dependencies. A new `jarvis-headless` crate provides the headless binary, depending on `jarvis-platform` and `naval-aviation-core` (lib). The existing CLI binary in `naval-aviation-core` remains unchanged with no new dependencies.

## Drivers

1. VR-only pilots need core + audio + PTT + speech + VR without a desktop window
2. Runtime services have zero Tauri dependencies but are trapped in the UI crate
3. Headless binary must not drag ~4MB of native C libs (cpal, gilrs, opus) when audio hardware is unnecessary
4. `naval-aviation-core` must remain a lower layer -- adding `jarvis-platform` as its dependency would create a Cargo cycle

## Crate Dependency Graph

```
naval-aviation-core (lib+bin)   jarvis-vr        vr-compositor    jarvis-utils
        ^           ^              ^                  ^
        |           |              |                  |
        |           +---+----------+------------------+
        |               |
        |        jarvis-platform (NEW)
        |           ^          ^
        |           |          |
        |      launcher    jarvis-headless (NEW)
        |      (Tauri)     (headless binary)
        |
        +--- CLI binary stays here (no jarvis-platform dep)
             (naval-aviation-core status/doctor/trace/etc.)
```

**Key invariant:** `naval-aviation-core` (both lib and bin) NEVER depends on `jarvis-platform`. The dependency arrow is strictly downward.

## Feature Gates

`jarvis-platform` exposes two feature gates for native hardware libraries:

| Feature | What it gates | Null impl when disabled |
|---------|--------------|------------------------|
| `audio-hardware` (default) | AudioCapture, AudioMixer, SfxBank, codecs (cpal, rubato, opusic-c, ogg) | `NullAudioCapture` (returns silence), `NullAudioMixer` (no-ops) |
| `gamepad` (default) | Joystick listener (gilrs) | `start_joystick_listener()` becomes a no-op |

`cargo check -p jarvis-platform --no-default-features` compiles without any native C libraries.

## Alternatives Considered

- **Adding `headless` subcommand to existing CLI binary:** Rejected -- would create a Cargo dependency cycle (`naval-aviation-core` -> `jarvis-platform` -> `naval-aviation-core`).
- **Moving CLI binary out of `naval-aviation-core`:** Rejected -- higher blast radius for marginal UX benefit.
- **Feature-gated headless in launcher:** Rejected -- does not enforce architectural separation at crate level.
- **`#[cfg]`-switched VrSettings type:** Rejected -- makes cross-platform tests brittle. `VrSettingsCompat` provides stable shape everywhere.

## Key Design Decisions

- **`RuntimeEventBus` trait** with unified `RuntimeEvent` enum provides observability/decoupling with minimal trait churn. Headless mode uses `LoggingEventBus`; Tauri uses `TauriEventBus` with `app.emit()`.
- **`VrSettingsCompat`** gives stable type shape cross-platform without losing typed access on Windows. Unknown fields preserved via `#[serde(flatten)]`.
- **`UxEventSink` trait** takes `serde_json::Value` so payload structs stay `pub(crate)` in `jarvis-platform`.
- **Thin Tauri wrappers** in launcher's `commands/` for the 4 functions that had `#[tauri::command]` annotations.

## Consequences

- ~15-20 files moved from `src/ui-desktop/` to `jarvis-platform/src/`
- 2 new crates added to workspace (`jarvis-platform`, `jarvis-headless`)
- 4 `#[tauri::command]` annotations stripped; thin wrappers added in launcher
- `Settings.vr` field type changed from `jarvis_vr::VrSettings` to `VrSettingsCompat`
- Headless invocation is `jarvis-headless` (separate binary)
- `wire_tauri()` shrinks from ~200 lines to ~60 lines

## Follow-ups

- Phase 5.2: Process separation -- `jarvis-platform` runs as a daemon, launcher connects via WebSocket
- Phase 5.3: Core discovery protocol -- launcher auto-detects running headless instance

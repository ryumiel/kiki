# ADR-005: Headless Core Mode via kiki-runtime Crate Extraction

## Context

1. VR-only pilots need core + audio + PTT + speech + VR without a desktop window
2. Runtime services have zero Tauri dependencies but are trapped in the UI crate
3. Headless binary must not drag ~4MB of native C libs (cpal, gilrs, opus) when audio hardware is unnecessary
4. `kiki-core` must remain a lower layer -- adding `kiki-runtime` as its dependency would create a Cargo cycle

### Crate Dependency Graph

```
kiki-core (lib+bin)   kiki-vr        kiki-vr-compositor    kiki-tools
        ^           ^              ^                  ^
        |           |              |                  |
        |           +---+----------+------------------+
        |               |
        |        kiki-runtime (NEW)
        |           ^          ^
        |           |          |
        |      desktop     kiki-headless (NEW)
        |      (Tauri)     (headless binary)
        |
           +--- higher-level wrappers and CLIs depend on runtime; `kiki-core`
                   remains below the runtime layer
```

**Key invariant:** `kiki-core` (both lib and bin) NEVER depends on `kiki-runtime`. The dependency arrow is strictly downward.

### Feature Gates

`kiki-runtime` exposes two feature gates for native hardware libraries:

| Feature | What it gates | Null impl when disabled |
|---------|--------------|------------------------|
| `audio-hardware` (default) | AudioCapture, AudioMixer, SfxBank, codecs (cpal, rubato, opusic-c, ogg) | `NullAudioCapture` (returns silence), `NullAudioMixer` (no-ops) |
| `gamepad` (default) | Joystick listener (gilrs) | `start_joystick_listener()` becomes a no-op |

`cargo check -p kiki-runtime --no-default-features` compiles without any native C libraries.

## Decision

Extract runtime services (audio, PTT, speech pipeline, bridge, settings, supervisor, wiring) from the `desktop` crate into a new `kiki-runtime` crate with feature-gated hardware dependencies. A new `kiki-headless` crate provides the headless binary, depending on `kiki-runtime` and `kiki-core` (lib).

Implementation note (2026-03-07): `kiki-cli` later moved into `kiki-tools`, but
the core invariant from this ADR still stands: `kiki-core` never depends on
`kiki-runtime`.

### Key Design Decisions

- **`RuntimeEventBus` trait** with unified `RuntimeEvent` enum provides observability/decoupling with minimal trait churn. Headless mode uses `LoggingEventBus`; Tauri uses `TauriEventBus` with `app.emit()`.
- **`VrSettingsCompat`** gives stable type shape cross-platform without losing typed access on Windows. Unknown fields preserved via `#[serde(flatten)]`.
- **`UxEventSink` trait** takes `serde_json::Value` so payload structs stay `pub(crate)` in `kiki-runtime`.
- **Thin Tauri wrappers** in the desktop app's `commands/` for the 4 functions that had `#[tauri::command]` annotations.

## Rationale

This separation keeps the Core below runtime services while allowing headless operation without unnecessary native hardware dependencies.

## Rejected alternatives

- **Adding `headless` subcommand to existing CLI binary:** Rejected -- would create a Cargo dependency cycle (`kiki-core` -> `kiki-runtime` -> `kiki-core`) — 2026-03-06.
- **Moving CLI binary out of `kiki-core`:** Rejected -- higher blast radius for marginal UX benefit — 2026-03-06.
- **Feature-gated headless in desktop:** Rejected -- does not enforce architectural separation at crate level — 2026-03-06.
- **`#[cfg]`-switched VrSettings type:** Rejected -- makes cross-platform tests brittle. `VrSettingsCompat` provides stable shape everywhere — 2026-03-06.

## Consequences

- ~15-20 files moved from `crates/kiki-desktop/src/` to `kiki-runtime/src/`
- 2 new crates added to workspace (`kiki-runtime`, `kiki-headless`)
- 4 `#[tauri::command]` annotations stripped; thin wrappers added in desktop
- `Settings.vr` field type changed from `kiki_vr::VrSettings` to `VrSettingsCompat`
- Headless invocation is `kiki-headless` (separate binary)
- `wire_tauri()` shrinks from ~200 lines to ~60 lines

### Follow-ups

- Phase 5.2: Process separation -- `kiki-runtime` runs as a daemon, desktop app connects via WebSocket
- Phase 5.3: Core discovery protocol -- desktop app auto-detects running headless instance

## Decision history

- 2026-03-06 — created — [commit 9da6556](https://github.com/ryumiel/kiki/commit/9da6556)
- 2026-09-19 — Restructured this record into the AFDS decision-record format — preserve its decision and history under the current documentation standard — [commit 6ff8113](https://github.com/ryumiel/kiki/commit/6ff8113ab8a5aad887245bf23a9cb1b573fdf136)
- 2026-09-19 — renamed from `adr-005-headless-core-mode.md` — [migration commit 5b82bef](https://github.com/ryumiel/kiki/commit/5b82bef68a8e57112a27f57d03383cf21157bd66)

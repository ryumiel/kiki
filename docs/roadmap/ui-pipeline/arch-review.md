# UI Layer Architecture Review

> **Date:** 2026-02-28
> **Scope:** `ui-desktop`, `kiki-vr`, `kiki-vr-compositor`, `openxr-layer`, `kiki-desktop`

## Layer Dependency Graph

```
                    ┌────────────────────────────┐
                    │  kiki-desktop (React frontend)  │
                    │  desktop/src/              │
                    └────────────┬───────────────┘
                                 │ Tauri IPC (invoke/listen)
                    ┌────────────▼───────────────┐
                    │  ui-desktop (Tauri backend) │
                    │  src/ui-desktop/            │
                    └──┬────────────┬────────────┘
                       │            │
            ┌──────────▼──┐   ┌────▼──────────────┐
            │ kiki-core   │   │ kiki-vr            │
            │ (domain)    │   │ (VR adapter)       │
            └─────────────┘   └────┬──────────────┘
                                   │
                          ┌────────▼─────────────┐
                          │ kiki-vr-compositor    │
                          │ (rendering engine)    │
                          └────────┬─────────────┘
                                   │ shared memory (IPC)
                          ┌────────▼─────────────┐
                          │ openxr-layer (C++ DLL)│
                          │ (OpenXR injection)    │
                          └──────────────────────┘
```

Dependencies are intended to be **unidirectional** (verify with `cargo tree` / workspace graph).

Notes on naming in this doc:

- **kiki-desktop (React frontend)** refers to `desktop/src/`.
- **desktop/src-tauri (Rust crate)** is the Tauri host binary that compiles the **ui-desktop** backend module (under `src/ui-desktop/`).

The Cargo dependency chain (Rust crates) is:

- `desktop/src-tauri` → `kiki-core`, `kiki-vr` (Windows cfg)
- `kiki-vr` → `kiki-core`, `kiki-vr-compositor` (Windows cfg)
- `kiki-vr-compositor` → standalone (no core dependency)
- `openxr-layer` → standalone C++ (reads shared memory protocol only)

---

## Roles & Responsibilities

| Layer | Owns | Does NOT Own |
|-------|------|-------------|
| **kiki-core** (`kiki-core`) | Intent recognition, command dispatch, `OverlayPayload` emission, `WorldModel`, `SpeechHandle`, `CoreRuntime` | Audio devices, PTT hardware, window lifecycle, rendering |
| **ui-desktop** (Tauri backend module) | Tauri lifecycle, audio capture/mixer, PTT event loop, bridge client, VR wiring, settings persistence, process supervisor, composition/wiring of core services | Intent business logic (rules), VR rendering, atlas packing |
| **kiki-vr** | Translating `OverlayPayload` → `VrWidget`, zone-based state management (FIFO stacks, auto-dismiss), shared memory writes, `!Send` COM isolation via `VrOverlayHandle` | Rendering pixels, OpenXR frames, UI layout decisions |
| **kiki-vr-compositor** | Atlas packing (Direct2D), cylindrical layout math, triple-buffer protocol, theme/style config, 2D/3D preview app | Core domain types, PTT, audio, network |
| **openxr-layer** | OpenXR hook chain (`xrEndFrame` interception), D3D11 texture upload, quad layer composition, app-filter (DCS-only activation), SHM reading | Widget semantics, atlas rendering, overlay business logic |
| **kiki-desktop** (React) | View rendering, Tauri event subscription, UI state management, settings forms | All backend logic |

---

## Architecture Strengths

### 1. Clean Dependency Direction

`kiki-vr-compositor` has zero dependency on `kiki-core`.
The rendering engine is domain-agnostic and could theoretically be reused
for non-DCS overlays. The OpenXR layer is a completely separate C++ project
that communicates only via the shared-memory protocol — maximum decoupling.

### 2. Well-Defined Protocol Boundary (Shared Memory)

`crates/kiki-vr-compositor/src/protocol.rs` and the C++ `protocol.h` define a `repr(C)`
ABI contract with `static_assert` size guards on both sides. The triple-buffer
pattern (`crates/kiki-vr-compositor/src/triple_buffer.rs`) is lock-free SPSC, designed for
real-time-ish production/consumption. Version and magic fields enable
forward-compatible evolution.

### 3. VrOverlayHandle Bridge Pattern

The `!Send` COM constraint is handled correctly: a dedicated `std::thread`
owns the `VrOverlay`, communicates via bounded `sync_channel(64)`, and the
handle is `Send+Sync` (verified by compile-time assertions in
`crates/kiki-vr/src/handle.rs`). Drain-on-timeout + periodic tick (250ms) looks like
housekeeping/backpressure control (confirm it is not tied to frame cadence).

### 4. Domain Logic Stays in Core

PTT dispatch delegates to `PttDispatcher` in core (not in ui-desktop).
`src/ui-desktop/ptt/event_loop.rs` is an orchestration adapter — it wires
channels and calls core methods but contains no recognition or routing logic.
This is explicitly documented in `src/ui-desktop/architecture.md`.

### 5. Comprehensive Test Coverage in Pure-Logic Layers

- `kiki-vr-compositor`: `zone_layout.rs` (15+ tests), `triple_buffer.rs` (5 tests),
  `theme.rs` (8+ tests)
- `crates/kiki-vr/src/vr_bridge.rs`: 20+ unit tests covering zone state, widget
  conversion, eviction, auto-dismiss, settings updates, and mock data

Many of these are domain-portable (zone/layout/protocol logic); however,
some tests and modules are still Windows-gated today, so treat portability as
an explicit goal to validate rather than an assumed property.

---

## Architecture Concerns

### 1. `main.rs` Is a Large Composition Root

`src/ui-desktop/main.rs` is currently ~628 lines (as of 2026-02-28) and contains
`setup()` wiring, tray setup, port checking,
bridge connection, VR overlay wiring, audio pipeline construction, settings
loading, shutdown handling, and test helpers — all in one function body. The
`setup` closure alone is several hundred lines.

While individual subsystems are extracted (`ptt/event_loop.rs`, `commands/`,
`audio/`), the composition root is fragile:

- Adding a new subsystem requires editing the same 500-line closure.
- The wiring itself is not unit-testable (Tauri `setup()` coupling).
- Mix of `block_on` and `spawn` calls makes the concurrency model hard
  to reason about.

**Recommendation:** Extract a `RuntimeWiring` or `AppBootstrap` struct that
takes `CoreRuntime + config` and produces all `Arc`'d handles in a testable,
non-Tauri context. The `setup` closure then becomes a ~50-line bridge between
Tauri and the bootstrap.

### 2. Dual Overlay Event Systems

There are two distinct overlay event mechanisms that overlap:

- `src/ui-desktop/overlay/events.rs`: `OnceLock<mpsc::Sender<OverlayEvent>>`
  with global statics — a basic pub/sub for Show/Hide/Update.
- `src/ui-desktop/overlay_bridge.rs`: Direct
  `app_handle.emit("overlay-trigger", payload)` Tauri events.
- Core's `overlay_tx: broadcast::Sender<OverlayPayload>` for VR overlay payloads.

The `overlay/events.rs` global static channel appears to have **no subscribers**
(no call sites of `subscribe_to_events()` found outside the module). The actual
desktop overlay flow uses
`overlay_bridge.rs` (Tauri emit), while VR uses the core broadcast channel →
`VrOverlayHandle`. This creates confusion about which path to use.

**Recommendation (choose one):**

- Remove `overlay/events.rs` entirely (and its emitters) if nothing will
  subscribe to it.
- Or wire `OverlayEvent` into the desktop overlay bridge as the single internal
  overlay bus, and remove ad-hoc parallel paths.

### 3. `kiki-vr-compositor` Atlas Depends on Windows APIs

Despite being architecturally domain-agnostic, `crates/kiki-vr-compositor/src/atlas.rs`
uses Direct2D/DirectWrite COM APIs for text rendering. This means the core
rendering pipeline is Windows-only even though the layout, zone, theme, and
protocol modules are cross-platform.

The shared-memory producer/consumer pieces are already Windows-gated, but
`atlas.rs` is not gated — it will fail to compile on Linux due to `windows`
crate usage.

**Impact on testability:** The `atlas.rs` unit tests require Windows. All
other `kiki-vr-compositor` modules *are* testable cross-platform.

**Recommendation:** Split atlas rendering behind a trait (`AtlasRenderer`)
with a Direct2D Windows impl and a headless/stub impl for testing and Linux
builds. The widget-to-pixel boundary should be a trait, not a concrete type.

### 4. `kiki-vr` VrBridge Testability Limitation

`crates/kiki-vr/src/vr_bridge.rs` tests construct full `VrBridge` instances, which
requires `ShmProducer::new()` and `Atlas::new()`. `Atlas::new()` initializes
COM (DirectWrite). The 20+ tests in `vr_bridge.rs` only pass on Windows.
There is no way to inject a mock atlas or mock SHM producer.

**Recommendation:** Extract the payload-to-widget translation and zone state
management into a `VrBridgeState` struct that does not depend on `Atlas` or
`ShmProducer`. `VrBridge` then composes `VrBridgeState + Atlas + ShmProducer`.
This would make the 20+ zone/widget tests cross-platform.


### 5. OpenXR Layer Has Minimal Automated Testing

The only test is `openxr-layer/tests/shmem_smoke.cpp` — a C++ smoke test
for `ShmReader`. There is no test for:

- `OverlayRenderer::render_frame()` (quad layer math, UV conversion, atlas upload)
- `layer.cpp` hook chain logic (dispatch table, session state management)
- `app_filter.cpp` (DCS detection beyond unit-level string matching)

The D3D11 dependency makes GPU-level testing hard, but the dispatch table
(`InstanceDispatch`, session routing) and quad layer math could be unit-tested
in isolation.

**Recommendation:** Extract `rebuild_quad_layers()` into a pure function
that takes a `LayoutDescriptor` and returns `vector<XrCompositionLayerQuad>`
without needing a live device context.

### 6. kiki-desktop Frontend Has Thin API Abstraction

The React frontend (`desktop/src/App.tsx`) directly calls `invoke()` for
every Tauri command. `desktop/src/core/coreApi.ts` wraps only 2 of ~35
commands (`getHealth`, `getState`). All other commands are called directly
via `invoke()` scattered across components.

**Impact:**

- No centralized API surface for mocking.
- No consistent error handling pattern.
- No type safety beyond ad-hoc TypeScript interfaces defined individually
  in each component.

**Recommendation:** Expand `coreApi.ts` into a typed SDK that wraps all
Tauri commands. This enables:

- Unit testing components with a mocked API layer.
- Consistent error handling.
- Type validation against the Rust command signatures.

### 7. No Integration Test for the Full VR Pipeline

The VR data flows through 4 process boundaries: Core → kiki-vr → shared
memory → openxr-layer. Each segment is individually tested, but there is no
end-to-end test that validates: "Given `OverlayPayload::Subtitle`, the
correct quad layer appears in the `XrFrameEndInfo`."

This is partially mitigated by the strong `repr(C)` protocol with size
assertions, but the widget-to-atlas-to-UV-to-quad path has no E2E coverage.

---

## Flexibility Assessment

| Scenario | Difficulty | Notes |
|----------|-----------|-------|
| Add a new widget type (e.g., `Waypoint`) | Medium | Add `VrWidget` variant, `payload_to_widget` in `vr_bridge.rs`, atlas render in `atlas.rs`, zone config in `VrSettings`. Well-structured but touches 4 files across 2 crates. |
| Support a non-VR overlay (e.g., StreamDeck) | Medium | `kiki-vr-compositor` protocol is reusable. New consumer reads SHM. But atlas rendering is Direct2D-coupled. |
| Swap rendering backend (GPU → software) | Hard | `Atlas` deeply wired to DirectWrite/Direct2D COM. Would need the trait extraction above. |
| Add a new Tauri command | Easy | Add to `commands/` module, register in `invoke_handler!`. Pattern is clear and consistent. |
| Replace VR runtime (SteamVR → Meta native) | Easy | OpenXR-based (hooks `xrEndFrame`). Likely runtime-agnostic, but verify with a runtime/extension compatibility matrix. |
| Test VR bridge logic without Windows | Hard | `VrBridge` depends on COM atlas. `VrBridgeState` extraction needed. |

---

## Summary Scorecard

| Dimension | Score | Rationale |
|-----------|-------|-----------|
| **Layer Separation** | 8 / 10 | Clean unidirectional deps. Core has no UI knowledge. VR pipeline is well-segmented. Minor issue: dual overlay event systems. |
| **Flexibility** | 7 / 10 | Adding widgets/commands is straightforward. Swapping renderers or testing sans-Windows is harder due to concrete COM coupling. |
| **Testability** | 7 / 10 | Pure-logic modules (zone, layout, theme, triple-buffer) are well-tested. `VrBridge` and `Atlas` are tied to Windows COM. Front-end API layer too thin for mocking. `main.rs` setup is not testable. |
| **RnR Clarity** | 9 / 10 | Each layer's responsibility is well-documented (`src/ui-desktop/README.md`, `src/ui-desktop/architecture.md`). Thread model is charted. The "Core owns / UI owns" split is explicit. |

---

## Top 3 Actionable Recommendations

1. **Extract `AppBootstrap` from `main.rs`** — Move the 500-line setup
   closure into a testable struct that does not depend on Tauri. This
   decouples composition wiring from the Tauri runtime, enables unit
   testing of the wiring logic, and reduces `main.rs` to a thin bridge.

  Done when:

- `main.rs` is primarily Tauri glue (setup + command registration + window/tray wiring).
- Bootstrap can be constructed in a unit test without starting Tauri.
- At least one smoke test validates key subsystems initialize without panicking.

1. **Trait-gate `Atlas` rendering** — Introduce `trait AtlasRenderer` so
   `VrBridge`/`VrBridgeState` zone tests can run cross-platform with a
   mock renderer. Unlocks Linux CI for ~20 existing tests.

  Done when:

- `kiki-vr-compositor` builds on non-Windows with a defined stub backend, or `atlas` is gated behind `#[cfg(windows)]`.
- The portable subset of tests (layout/theme/triple-buffer/zone logic) runs in CI on non-Windows.
- Windows keeps the Direct2D renderer path with no behavioral regression.

1. **Expand `coreApi.ts`** — Wrap all 35 Tauri commands into a typed SDK
   with consistent error handling. Enables component unit testing with
   mocked backends (see `desktop/src/core/coreApi.ts`).

  Done when:

- UI components do not call `invoke()` directly (except inside the API wrapper).
- The API wrapper returns a consistent result/error shape.
- Components can be unit-tested with a mocked API surface.

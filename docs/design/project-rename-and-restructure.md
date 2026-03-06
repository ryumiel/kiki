# Design: Project Rename & Workspace Restructure

**Status:** In Progress
**Date:** 2026-03-06

## Motivation

The project has grown organically and accumulated naming inconsistencies:

1. **Mixed prefixing** — Some crates use `jarvis-*`, some use domain names (`naval-aviation-core`), some are bare (`launcher`, `vr-compositor`, `elevated-helper`).
2. **Non-intuitive names** — `naval-aviation-core` describes the domain, not the project. `launcher` is too generic. `jarvis-platform` says "platform" but actually means "runtime services".
3. **Workspace root anti-pattern** — The root `Cargo.toml` doubles as both the virtual workspace manifest and the `naval-aviation-core` package. In idiomatic Rust, the workspace root should be a pure virtual manifest.
4. **Flat directory sprawl** — Crate directories are scattered at the repo root alongside non-crate directories (`docs/`, `contracts/`, `scripts/`, `third_party/`), making it hard to see what's a crate and what isn't.
5. **Monolithic core** — `naval-aviation-core` carries 4 distinct responsibilities (domain logic, speech pipeline, DCS adapters, API server) across ~115 source files.
6. **Generic service name** — `agent-service` doesn't convey project identity or role.

The project is being renamed from **Jarvis** to **Kiki**. This is a pre-release project with no public releases, so no backward compatibility or migration strategy is required.

## Goals

- Unified `kiki-*` prefix for all crates and services
- Each name's second segment conveys the component's role
- Idiomatic Rust workspace layout with a `crates/` directory
- Virtual workspace root (no `[package]` in root `Cargo.toml`)
- Split the monolithic core into focused crates along natural seam lines
- Rename the Node.js service to match the new naming scheme

## Non-Goals

- Changing the OpenXR layer name (C++ project, separate build system)
- Backward compatibility shims or dual-name support (pre-release project)

---

## Current State

### Directory Layout

```
jarvis/
  Cargo.toml              # workspace + naval-aviation-core package (anti-pattern)
  src/                    # naval-aviation-core source
    core/                 # domain logic (~30 files)
    adapters/             # DCS-BIOS, VAICOM, DCS-Lua (~25 files)
    api/                  # HTTP/WebSocket IPC server (3 files)
    runtime/              # CoreRuntime + 8 task submodules (9 files)
    cli/                  # CLI entry point
    bin/generate_catalog/ # catalog generation binary
    ui-desktop/           # Tauri desktop binary source (15+ files: wiring, commands, audio, PTT, supervisor)
    lib.rs
  jarvis-platform/
  jarvis-headless/
  jarvis-vr/
  jarvis-utils/
  vr-compositor/
  elevated-helper/
  launcher/               # React/TS frontend
    src-tauri/            # Tauri Rust config (Cargo.toml, tauri.conf.json)
                          # NOTE: binary source is at ../../src/ui-desktop/main.rs
  agent-service/          # Node.js AI orchestration service
```

### Component Inventory

| Current Name | Package Name | Directory | Role |
|---|---|---|---|
| `naval-aviation-core` | `naval-aviation-core` | `src/` (workspace root) | Core domain: intents, speech, adapters, world model, API, runtime |
| `jarvis-platform` | `jarvis-platform` | `jarvis-platform/` | Runtime services: audio, PTT, bridge, settings, wiring |
| `jarvis-headless` | `jarvis-headless` | `jarvis-headless/` | Headless CLI binary |
| `launcher` | `launcher` | `launcher/src-tauri/` + `src/ui-desktop/` | Tauri desktop app binary |
| `jarvis-vr` | `jarvis-vr` | `jarvis-vr/` | VR runtime: overlay handle, bridge, profiles, health |
| `vr-compositor` | `vr-compositor` | `vr-compositor/` | VR rendering: atlas, layout, shared memory, widgets |
| `jarvis-utils` | `jarvis-utils` | `jarvis-utils/` | CLI tools: VAICOM patcher, DCS backup, live testing |
| `elevated-helper` | `jarvis-elevated-helper` | `elevated-helper/` | Windows elevated privilege helper |
| `agent-service` | `agent-service` (npm) | `agent-service/` | AI voice orchestration: xAI Grok, LiveKit, intent coordination |

### Problems

1. `naval-aviation-core` is not prefixed and the name describes a domain, not a component
2. `launcher` is too generic — no project prefix, no role hint
3. `elevated-helper/` directory doesn't match `jarvis-elevated-helper` package name
4. `vr-compositor` has no project prefix while `jarvis-vr` does
5. Core source lives at workspace root `src/` — unconventional, confusing for newcomers
6. `jarvis-platform` says "platform" but it's really the runtime service layer
7. `naval-aviation-core` is a monolith with 4+ distinct responsibilities
8. `agent-service` is generic — could be any service for any project
9. `src/ui-desktop/` lives at workspace root but belongs to the launcher crate — confusing cross-directory binary reference
10. `src/runtime/` is a 9-file orchestration hub that imports from every module — tangled composition root

---

## Proposed State

### Part A: Naming Scheme — `kiki-<role>`

Every component gets the `kiki-` prefix. The second segment describes the architectural role.

#### Rust Crates

| Current | Proposed | Rationale |
|---|---|---|
| `naval-aviation-core` (domain) | **`kiki-core`** | Domain logic and application infrastructure: intents, routing, world model, rules, checklists, context, overlay types, config, logging, session persistence, contracts. |
| `naval-aviation-core` (speech) | **`kiki-speech`** | Speech pipeline: Vosk recognition, grammar, VAD, orchestrator, actor, radio sessions, dispatch. Extracted from core. |
| `naval-aviation-core` (adapters) | **`kiki-dcs`** | DCS adapters: DCS-BIOS telemetry, VAICOM protocol, DCS-Lua commands, sim trait, transport. All external DCS integration. |
| `naval-aviation-core` (API) | **`kiki-api`** | IPC server, world model, subscriptions. Depends on `kiki-core` (types/traits) and `kiki-dcs` (WorldModel consumes DCS data types). Accepts `dyn ApiRuntime` for runtime decoupling. |
| `naval-aviation-core` (runtime) | → **`kiki-runtime`** | `CoreRuntime` + all `src/runtime/` task submodules merge into `kiki-runtime` (the former `jarvis-platform`). This is the composition root that wires core, speech, DCS, and API together. |
| `jarvis-platform` | **`kiki-runtime`** | GUI-independent runtime services (audio, PTT, bridge, wiring) + `CoreRuntime` orchestration. The integration hub. |
| `jarvis-headless` | **`kiki-headless`** | Headless CLI binary. Clear and unchanged in role. |
| `launcher` + `src/ui-desktop/` | **`kiki-desktop`** | Tauri desktop application. All Tauri binary source (`src/ui-desktop/`) moves into this crate. |
| `jarvis-vr` | **`kiki-vr`** | VR runtime wrapper. Short, clear. |
| `vr-compositor` | **`kiki-vr-compositor`** | VR rendering engine. Grouped with `kiki-vr` by prefix. |
| `jarvis-utils` | **`kiki-tools`** | User-facing CLI utilities + `generate-catalog` and CLI binary from the old core. |
| `elevated-helper` | **`kiki-elevated-helper`** | Windows elevated privilege helper. Prefix aligned. |

#### Node.js Service

| Current | Proposed | Rationale |
|---|---|---|
| `agent-service` | **`kiki-rio`** | AI voice orchestration: xAI Grok realtime via LiveKit, intent coordination, Jester AIRIO, TTS feedback. Named after the F-14 RIO (Radio Intercept Officer) — the backseat crew member who manages comms, radar, and weapons systems. The service plays the same role: it listens, interprets, and coordinates on behalf of the pilot. |

### Part B: Core Split

The current `naval-aviation-core` monolith splits into 4 focused crates. `CoreRuntime` (the composition root) merges into `kiki-runtime`.

```
naval-aviation-core (current monolith, ~115 files)
  ├── src/core/              ──→  kiki-core       (domain + app infrastructure)
  │   └── src/core/speech/   ──→  kiki-speech     (speech pipeline)
  ├── src/adapters/          ──→  kiki-dcs        (DCS adapters)
  ├── src/api/               ──→  kiki-api        (IPC server, trait-based)
  ├── src/runtime/           ──→  kiki-runtime    (composition root, merges with jarvis-platform)
  ├── src/ui-desktop/        ──→  kiki-desktop    (Tauri binary source)
  ├── src/cli/               ──→  kiki-tools      (CLI binary)
  └── src/bin/generate_catalog/ → kiki-tools      (catalog generator)
```

#### Dependency Graph (post-split)

```
kiki-core          (no kiki deps — the leaf)
kiki-dcs       ──→  kiki-core
kiki-speech    ──→  kiki-core
kiki-api       ──→  kiki-core, kiki-dcs  (WorldModel consumes DCS data types; ApiRuntime trait for runtime decoupling)
kiki-runtime   ──→  kiki-core, kiki-speech, kiki-dcs, kiki-api  (composition root)
kiki-headless  ──→  kiki-runtime, kiki-core
kiki-desktop   ──→  kiki-runtime, kiki-core, kiki-tools
kiki-vr        ──→  kiki-core
kiki-vr-compositor  (standalone, no kiki deps)
kiki-tools     ──→  kiki-core, kiki-dcs
kiki-rio       ──→  (communicates via WebSocket IPC, no Rust dependency)
```

> **Key invariant:** The graph is strictly acyclic. `kiki-core` is a leaf with no kiki dependencies. `kiki-speech` and `kiki-dcs` depend only on `kiki-core`. `kiki-api` depends on `kiki-core` and `kiki-dcs` (WorldModel consumes DCS data types directly). `kiki-runtime` is the composition root that depends on all four.

#### API trait boundary

`kiki-api` depends on `kiki-core` (traits/types) and `kiki-dcs` (WorldModel consumes DCS data types). It does NOT depend on `CoreRuntime` — the server accepts `Arc<RwLock<dyn ApiRuntime>>` (trait defined in `kiki-api::runtime_trait`). `AudioHealthSnapshot` lives in `kiki-core::audio_health`. `ValidationContextProvider` lives in `kiki-core::world_model_types`.

The concrete `ApiRuntime` implementation (`CoreRuntime`) lives in `kiki-runtime`, which constructs the API server with the real implementation. WorldModel write methods (`update_from_telemetry`, etc.) take DCS types as parameters, but only `kiki-runtime` calls them in production — read methods return only `kiki-core` types.

#### Cross-boundary dependency: `agent_audio_sender`

`src/core/speech/agent_audio_sender.rs` imports `adapters::transport::binary_audio` (→ `kiki-dcs`). This creates an unwanted `kiki-speech` → `kiki-dcs` dependency. **Resolution:** Move `agent_audio_sender.rs` to `kiki-runtime` — it is WebSocket networking (fire-and-forget audio streaming), not speech recognition logic.

#### What goes where

**`kiki-core`** — Domain logic and application infrastructure:
- `core/intents/` — intent catalog, capabilities
- `core/routing.rs` — recipient classes, addressing policy
- `core/world_model/` — cockpit state, DCS-BIOS mappings, recipient data
- `core/comms/` — communication intents
- `core/rules.rs` — rule evaluation
- `core/checklists/` — checklist definitions and runner
- `core/mission/` — mission context, providers
- `core/context.rs`, `context_v2.rs` — context management
- `core/overlay.rs` — overlay state types
- `core/messages/` — message correlation
- `core/transcript.rs` — transcript management
- `core/subscriptions.rs` — event subscriptions
- `core/tool_bridge.rs` — tool request construction
- `core/frequency.rs`, `core/ingest.rs`, `core/paths.rs`
- `core/config_registry.rs`, `core/dotenv.rs`
- `core/logging.rs`, `core/logging/events.rs`, `core/session_log.rs`
- `core/contracts/` — JSON schema validation, IPC contract types (`ToolRequest`, `ToolResponse`, `OverlayPayload`, etc.)

> **Note:** `core/contracts/` contains the most widely-shared types in the project (used by `kiki-dcs`, `kiki-api`, `kiki-runtime`, `kiki-vr`). All downstream crates access them via `kiki_core::contracts`.
>
> **Note on scope:** This crate includes application infrastructure (config, logging, session persistence, dotenv) alongside domain logic. This is intentional — extracting a separate `kiki-infra` crate would be over-splitting for the current project size.

**`kiki-speech`** — Speech recognition pipeline, depends on `kiki-core` for types:
- `core/speech/mod.rs` — public API, factory, types
- `core/speech/actor.rs` — `SpeechHandle` (press/release)
- `core/speech/orchestrator.rs` — recognition orchestrator
- `core/speech/worker.rs` — Vosk worker thread
- `core/speech/grammar.rs` — dynamic structured grammar
- `core/speech/radio_session.rs` — radio session grammar setup
- `core/speech/vad.rs` — voice activity detection
- `core/speech/resampler.rs`, `audio_buffer.rs` — audio processing
- `core/speech/command_parser.rs` — command parsing
- `core/speech/recipient_resolver.rs`, `universal_resolver.rs`, `prefix_resolver.rs`, `callsign.rs`
- `core/speech/addressing_policy.rs` — addressing rules
- `core/speech/dispatch.rs` — low-level dispatch (note: `IntentExecutor` trait moves to `kiki-core` so `kiki-api` can use it without depending on `kiki-speech`)
- `core/speech/ptt_dispatcher.rs` — high-level PTT dispatch
- `core/speech/structured_payload.rs` — dispatch payload construction
- `core/speech/finalizer.rs` — recognition finalization
- `core/speech/session_state.rs` — session lifecycle
- `core/speech/circuit_breaker.rs` — fault tolerance
- `core/speech/metrics.rs` — speech metrics
- `core/speech/vosk_preflight.rs` — model validation
- `core/speech/agent_audio_router.rs` — audio routing logic (stays in speech)
- ~~`core/speech/agent_audio_sender.rs`~~ — **moves to `kiki-runtime`** (WebSocket networking, not speech logic)

**`kiki-dcs`** — DCS World adapters, depends on `kiki-core` for types:
- `adapters/dcs_bios/` — UDP telemetry parser, replay, checkpoint
- `adapters/vaicom/` — VAICOM protocol client, radio, Jester, events, mocks, intent mapping
- `adapters/dcs_lua/` — Lua command protocol
- `adapters/sim/` — abstract sim adapter trait
- `adapters/transport/` — WebSocket + binary audio transport types

**`kiki-api`** — IPC server + world model + subscriptions, depends on `kiki-core` and `kiki-dcs`:
- `server.rs` — HTTP server (accepts `dyn ApiRuntime`, not concrete `CoreRuntime`)
- `stream.rs` — SSE event streaming
- `world_model/` — WorldModel, CommsState, BIOS mappings, recipients, validation context
- `subscriptions.rs` — DCS-BIOS subscription engine
- `runtime_trait.rs` — `ApiRuntime` trait for runtime decoupling

**`kiki-runtime`** — Composition root (merges `jarvis-platform` + `src/runtime/`):
- `src/runtime/mod.rs` — `CoreRuntime` struct and orchestration
- `src/runtime/lua_task.rs` — DCS-Lua client task
- `src/runtime/monitor_tasks.rs` — monitoring tasks
- `src/runtime/udp_task.rs` — DCS-BIOS UDP listener
- `src/runtime/vaicom_task.rs` — VAICOM state manager
- `src/runtime/ws_capability_stream.rs` — capability streaming
- `src/runtime/ws_connection.rs` — WebSocket connection management
- `src/runtime/ws_inbound.rs` — WebSocket inbound handler
- `src/runtime/ws_task.rs` — WebSocket task
- `core/speech/agent_audio_sender.rs` — audio streaming to RIO service
- Plus all existing `jarvis-platform` modules (audio, PTT, bridge, settings, wiring, supervisor)

**`kiki-desktop`** — Tauri desktop binary:
- `src/ui-desktop/main.rs` — binary entry point
- `src/ui-desktop/wiring.rs` — Tauri-specific wiring
- `src/ui-desktop/commands/` — Tauri command handlers (audio, ptt, status, vr, process, test_recognition, session_events)
- `src/ui-desktop/audio/` — audio subsystem (capture, codec, devices, mixer, sfx)
- `src/ui-desktop/ptt/` — PTT subsystem
- `src/ui-desktop/ux_events.rs` — UX event types
- Plus Tauri config from `launcher/src-tauri/`

**`kiki-tools`** — CLI utilities:
- All existing `jarvis-utils/` modules
- `src/cli/main.rs` + `src/cli/standalone.rs` — standalone CLI binary (HTTP client, DCS-BIOS replay, VAICOM actions)
- `src/bin/generate_catalog/main.rs` — catalog generation tool

### Part C: Directory Layout

```
kiki/                              (repo root — renamed from jarvis/)
  Cargo.toml                       # virtual workspace only (no [package])
  .cargo/config.toml               # linker config (unchanged)
  crates/
    kiki-core/                     # domain logic (from src/core/, minus speech/)
    kiki-speech/                   # speech pipeline (from src/core/speech/)
    kiki-dcs/                      # DCS adapters (from src/adapters/)
    kiki-api/                      # IPC server (from src/api/)
    kiki-runtime/                  # jarvis-platform + src/runtime/ + agent_audio_sender
    kiki-headless/                 # was: jarvis-headless/
    kiki-desktop/                  # was: launcher/src-tauri/ + src/ui-desktop/
      src/
        main.rs                    # from src/ui-desktop/main.rs
        wiring.rs
        commands/
        audio/
        ptt/
        ux_events.rs
      tauri.conf.json
      Cargo.toml
    kiki-vr/                       # was: jarvis-vr/
    kiki-vr-compositor/            # was: vr-compositor/
    kiki-tools/                    # was: jarvis-utils/ + src/cli/ + src/bin/
    kiki-elevated-helper/          # was: elevated-helper/ (Windows only)
  desktop/                         # was: launcher/ (React/TS frontend only)
    src/
    e2e/
    package.json
  rio/                             # was: agent-service/ (Node.js AI service)
    src/
    tests/
    package.json
  contracts/                       # unchanged
  docs/                            # unchanged
  intent_definitions/              # unchanged
  openxr-layer/                    # unchanged (C++, not a Rust crate)
  scripts/                         # unchanged (update JarvisExport.lua → KikiExport.lua)
  test-data/                       # unchanged
  third_party/                     # unchanged
```

### Workspace `Cargo.toml`

```toml
[workspace]
members = [
    "crates/kiki-core",
    "crates/kiki-speech",
    "crates/kiki-dcs",
    "crates/kiki-api",
    "crates/kiki-runtime",
    "crates/kiki-headless",
    "crates/kiki-desktop",
    "crates/kiki-vr",
    "crates/kiki-vr-compositor",
    "crates/kiki-tools",
    # kiki-elevated-helper is Windows-only; omitted from default members.
    # Build explicitly: cargo build --manifest-path crates/kiki-elevated-helper/Cargo.toml
]
resolver = "2"
```

### `vosk-recognition` Feature Flag

The `vosk-recognition` feature currently lives in `naval-aviation-core` and is forwarded by `launcher`. After the split, it moves to `kiki-speech` and flows through Cargo's default feature resolution — no explicit forwarding needed at the desktop level.

```toml
# crates/kiki-speech/Cargo.toml
[features]
default = ["vosk-recognition"]
vosk-recognition = ["dep:vosk"]
```

Downstream crates (`kiki-runtime`, `kiki-desktop`) depend on `kiki-speech` with default features enabled, so Vosk is automatically compiled in. No `vosk-recognition` feature is needed in `kiki-runtime` or `kiki-desktop` — speech recognition is an implementation detail that shouldn't leak up the dependency chain.

To build without Vosk (e.g., for CI on machines without the Vosk DLL): `cargo check -p kiki-speech --no-default-features`.

> **`build.rs` migration:** The current `build.rs` resolves Vosk DLL paths relative to `CARGO_MANIFEST_DIR` (workspace root). After moving to `crates/kiki-speech/`, `CARGO_MANIFEST_DIR` changes. The `build.rs` must be updated to resolve `third_party/` relative to the workspace root (e.g., via `CARGO_WORKSPACE_DIR` or `../..` from the crate directory). This is an explicit step in Phase 1c.

### Tauri Configuration Changes

When `tauri.conf.json` moves to `crates/kiki-desktop/`, all relative paths must be updated:

| Field | Current (from `launcher/src-tauri/`) | New (from `crates/kiki-desktop/`) |
|---|---|---|
| `build.frontendDist` | `../dist` | `../../desktop/dist` |
| `build.beforeDevCommand` | `npm run dev` | `cd desktop && npm run dev` |
| `build.beforeBuildCommand` | `npm run build` | `cd desktop && npm run build` |
| `bundle.resources` | `../src/assets/voices/*.opus` | `../../desktop/src/assets/voices/*.opus` |
| `app.identifier` | `com.jarvis.launcher` | `com.kiki.desktop` |
| `app.productName` | `Jarvis Launcher` | `Kiki` |

### Key Layout Decisions

1. **`crates/` directory** — All Rust crates live under `crates/`. This is the most common Rust workspace convention (used by rustc, cargo, bevy, ruff, etc.). It immediately distinguishes crates from non-Rust directories.

2. **Virtual workspace root** — The root `Cargo.toml` becomes a pure virtual manifest with only `[workspace]`. No package, no source at root.

3. **`desktop/` for frontend** — The React/TypeScript frontend moves from `launcher/` to `desktop/`. The Tauri Rust backend (including `src/ui-desktop/`) moves to `crates/kiki-desktop/`. This cleanly separates frontend (TS) from backend (Rust).

4. **`rio/` for AI service** — The Node.js service moves from `agent-service/` to `rio/`. Package name becomes `kiki-rio`.

5. **Flat crates directory** — All crates at `crates/*`, no nesting. Simple to navigate.

6. **Core split into 4** — Natural seam boundaries: domain, speech, DCS adapters, API. Each crate has a single clear responsibility.

7. **`CoreRuntime` in `kiki-runtime`** — `CoreRuntime` is the composition root that wires all subsystems. It imports from core, speech, DCS, and API. It belongs in `kiki-runtime` (not `kiki-core`) to maintain an acyclic dependency graph.

8. **`kiki-api` uses trait objects** — The API server accepts trait objects from `kiki-core`, not concrete types from `kiki-runtime`. Concrete wiring happens in `kiki-runtime`. This keeps the dependency graph clean.

---

## Migration Plan

### Phase 0: Prerequisite — Rename repo root
- [x] Rename workspace root directory from `jarvis/` to `kiki/`
- [x] Verify all tools, IDE, and shell still work with new path

### Phase 1: Directory restructure + crate split + rename
Each crate extraction is atomic: move files, create `Cargo.toml`, wire dependencies, verify compilation. One crate at a time.

**Step 1a: Scaffold**
- [x] Create `crates/` directory
- [x] Rename `launcher/` to `desktop/`
- [x] Rename `agent-service/` to `rio/`

**Step 1b: Extract `kiki-core`** (the leaf — no kiki deps)
- [x] Create `crates/kiki-core/`
- [x] Move `src/core/` (minus `speech/`) to `crates/kiki-core/src/`
- [x] Move `src/lib.rs` re-exports for core modules
- [x] Create `crates/kiki-core/Cargo.toml` with appropriate dependencies
- [x] Verify: `cargo check -p kiki-core`

**Step 1c: Extract `kiki-speech`**
- [x] Create `crates/kiki-speech/`
- [x] Move `src/core/speech/` to `crates/kiki-speech/src/`
- [x] Move `agent_audio_sender.rs` out — it goes to `kiki-runtime` later
- [x] Add `kiki-core` dependency
- [x] Move `vosk-recognition` feature flag here
- [x] Update `build.rs` to resolve Vosk DLL/`third_party/` paths relative to workspace root (not `CARGO_MANIFEST_DIR`)
- [x] Verify: `cargo check -p kiki-speech`

> **Note (1c cleanup):** Root `Cargo.toml` still has `vosk` as a direct optional dep with its own `vosk-recognition = ["dep:vosk"]`. Since `src/` no longer uses `vosk` directly (only `#[cfg(feature = "vosk-recognition")]` gates remain), this can be simplified to `vosk-recognition = ["kiki-speech/vosk-recognition"]` and the root `dep:vosk` removed. Deferred to step 1f when the root crate is slimmed down.

**Step 1d: Extract `kiki-dcs`**
- [x] Create `crates/kiki-dcs/`
- [x] Move `src/adapters/` to `crates/kiki-dcs/src/`
- [x] Add `kiki-core` dependency
- [x] Verify: `cargo check -p kiki-dcs`

**Step 1e: Extract `kiki-api`**
- [x] Create `crates/kiki-api/`
- [x] Move `src/api/` to `crates/kiki-api/src/` (also moved `world_model/` and `subscriptions.rs` — they belong to the API layer)
- [x] Refactor server to accept trait objects (not concrete `CoreRuntime`) — `ApiRuntime` trait in `runtime_trait.rs`
- [x] Move `AudioHealthSnapshot` or equivalent trait to `kiki-core` — `kiki_core::audio_health::AudioHealthSnapshot`
- [x] Add `kiki-core` dependency only — **Deviation:** also added `kiki-dcs` (WorldModel uses vaicom types, subscriptions uses DcsBiosParser)
- [x] Verify: `cargo check -p kiki-api`

> **Note (1e extras):** Also moved `ValidationContextProvider` trait, `SourceStatus`, and source constants to `kiki-core::world_model_types` for orphan-rule compliance. Root crate re-exports `world_model` and `subscriptions` from kiki-api. Deleted 7 superseded source files. Updated MAP.md paths and `validate-doc-ports.mjs`.
>
> **Note (1e kiki-dcs dependency):** The `kiki-dcs` dependency is unavoidable because `WorldModel` directly consumes DCS adapter types (`F14Telemetry`, `TelemetryPayload`, `VaicomState`, `RadioEvent`, vaicom chunks) and `subscriptions.rs` uses `DcsBiosParser`. These are concrete data structs deserialized from DCS, not abstractions that can be hidden behind traits. Eliminating this dependency would require moving all DCS data types into `kiki-core`, defeating the purpose of `kiki-dcs` as a separate adapter crate. The dependency graph (`kiki-core → kiki-dcs → kiki-api → root`) remains acyclic.
>
> **Verified (Codex):** Only `kiki-runtime` calls WorldModel write methods (`update_from_telemetry`, etc.) in production code. WorldModel read methods (`validation_context()`, `resolve_radio_context()`, `get_snapshot_v2()`) return only `kiki-core` types, so downstream read-only consumers do not need `kiki-dcs`. No production code outside `kiki-runtime` and `kiki-api` directly accesses DCS-typed fields on `WorldModel.comms`. Impact on remaining steps (1f–1h, phases 2–4): none — `kiki-runtime` already depends on both `kiki-dcs` and `kiki-api`.

**Step 1f: Merge `CoreRuntime` into `kiki-runtime`**
- [x] Move `jarvis-platform/` to `crates/kiki-runtime/`
- [x] Move `src/runtime/` (all 9 files) into `crates/kiki-runtime/src/`
- [x] Move `agent_audio_sender.rs` into `crates/kiki-runtime/src/`
- [x] Add dependencies: `kiki-core`, `kiki-speech`, `kiki-dcs`, `kiki-api`
- [x] Rename package to `kiki-runtime`
- [x] Verify `vosk-recognition` default feature flows through from `kiki-speech`
- [x] Verify: `cargo check -p kiki-runtime`

> **Note (1f deviations):**
> - Also moved `tool_bridge.rs` and `capabilities.rs` into `kiki-runtime` (they depend on `CoreRuntime` and runtime-level types, making them part of the runtime crate's responsibility).
> - `jarvis-vr` was updated to depend on `kiki-core` directly instead of `naval-aviation-core` to break a cyclic dependency (`kiki-runtime → jarvis-vr → naval-aviation-core → kiki-runtime`). jarvis-vr only uses `contracts` and `context` from kiki-core.
> - `jarvis-headless` and `desktop/src-tauri` updated from `jarvis-platform` to `kiki-runtime`.
> - All `naval_aviation_core::` imports in ex-jarvis-platform files rewritten to appropriate `kiki_*` crate imports.
> - Test asset paths fixed to use `CARGO_MANIFEST_DIR`-relative paths (crate moved two levels deep under `crates/kiki-runtime/`).
> - Full workspace: `cargo check --workspace` clean, `cargo clippy -p kiki-runtime --all-targets -- -D warnings` clean, all tests pass (0 failures).

**Step 1g: Move remaining crates** ✅
- [x] Move `src/ui-desktop/` + `launcher/src-tauri/` → `crates/kiki-desktop/`
- [x] Move `jarvis-headless/` → `crates/kiki-headless/`
- [x] Move `jarvis-vr/` → `crates/kiki-vr/`
- [x] Move `vr-compositor/` → `crates/kiki-vr-compositor/`
- [x] Move `jarvis-utils/` + `src/cli/` + `src/bin/generate_catalog/` → `crates/kiki-tools/`
- [x] Move `elevated-helper/` → `crates/kiki-elevated-helper/`
- [x] Rename all package names in `Cargo.toml` files
- [x] Update all inter-crate `path` dependencies
- [x] Update Rust `use`/`extern crate` statements (lib names: `kiki_core`, `kiki_speech`, etc.)
- [x] Convert root `Cargo.toml` to virtual workspace
- [x] Verify: `cargo check --workspace`

> **Note (1g deviations):**
> - Root `Cargo.toml` converted to virtual workspace with all 11 crates in `[workspace.members]`.
> - Tauri config paths (`frontendDist`, `resources`) updated to account for new crate depth (`../../desktop/dist`, `../../desktop/src/assets/voices/*.opus`).
> - Orphan modules relocated: `src/core/messages/` → `kiki-dcs/src/messages/`, `src/core/speech/integration_tests.rs` → `kiki-runtime/tests/speech_integration.rs`, root `tests/*.rs` → appropriate crate `tests/` dirs.
> - Test scenario YAML files (`tests/scenarios/`) copied to `crates/kiki-dcs/tests/scenarios/` (integration tests use crate-root-relative paths).
> - `scenario-yaml` feature made default in both `kiki-dcs` and `kiki-tools` (was previously enabled via the old root crate; tests depend on it).
> - Deleted shim re-export files (`src/lib.rs`, `src/api/mod.rs`, `src/core/mod.rs`, etc.) that were only re-exporting from extracted crates.
> - Duplicate `#[cfg(test)] pub mod orchestrator_tests` in `kiki-speech/src/lib.rs` removed (already loaded via `#[path]` in orchestrator.rs).
> - Pre-existing clippy lints fixed in moved test files: `field_reassign_with_default`, `bool_assert_comparison`.
> - `vosk-recognition` feature forwarded through `kiki-speech` → `kiki-runtime` → `kiki-desktop`.
> - Full workspace: `cargo check --workspace` clean, `cargo clippy --workspace --all-targets -- -D warnings` clean, all tests pass (0 failures, excluding `kiki-elevated-helper` which requires Windows admin elevation).

**Step 1h: Tauri configuration** ✅
- [x] Update `tauri.conf.json` paths (see Tauri Configuration Changes table above)
- [x] Update `desktop/package.json` scripts for new Tauri crate location
- [x] Verify Vosk compiles in via default features (no explicit forwarding needed)
- [x] Verify: `cargo tauri dev` starts correctly

> **Note (1h deviations):**
> - `frontendDist` and `bundle.resources` were already updated in step 1g; step 1h updated the remaining fields: `productName` → `Kiki`, `identifier` → `com.kiki.desktop`, `beforeDevCommand`/`beforeBuildCommand` → `cd desktop && npm run …`, window title → `Kiki`.
> - Design doc table specified `cd ../../desktop && npm run dev` for `beforeDevCommand` (assuming CWD = crate dir), but Tauri v2 runs `beforeDevCommand` from the **workspace root**, not the `tauri.conf.json` directory. Corrected to `cd desktop && npm run dev`. Note: `frontendDist` and `bundle.resources` are resolved relative to the config file (not CWD), so `../../desktop/dist` remains correct for those.
> - Removed the `tauri` npm script from `desktop/package.json` — the npm Tauri CLI (`@tauri-apps/cli`) requires `src-tauri/` in the current directory, which no longer exists after the restructure. The canonical workflow is now `cargo tauri dev` from the workspace root. `@tauri-apps/cli` retained as devDependency for tooling (schema validation, icons). `"name": "launcher"` intentionally deferred to Phase 2.
> - Vosk feature chain verified: `kiki-desktop` → `kiki-speech/vosk-recognition` → `dep:vosk` (all default-enabled). `kiki-runtime` also forwards the same feature independently.
> - Verification: `cargo check --workspace` clean, `cargo clippy --workspace --all-targets -- -D warnings` clean, 1567 cargo tests pass (0 failures, excluding `kiki-elevated-helper` which requires Windows admin elevation), `tsc --noEmit` clean, vitest 188/188 pass, `cargo tauri dev` starts correctly (Vite on :1420, Rust binary compiles).

### Phase 2: Code references ✅
- [x] Rename env vars: `JARVIS_DATA_DIR` → `KIKI_DATA_DIR`, `JARVIS_DEV` → `KIKI_DEV`, `JARVIS_DEBUG` → `KIKI_DEBUG`
- [x] Update all string literals, log messages, error messages referencing "jarvis"
- [x] Update binary names in `[[bin]]` sections
- [x] Update `intent_definitions/` if any reference old names
- [x] Update `desktop/package.json` name, window titles
- [x] Update `rio/package.json` name to `kiki-rio`
- [x] Update RIO service references to old names/paths
- [x] Update scripts: `scripts/dcs/JarvisExport.lua` → `KikiExport.lua`
- [x] Update all other scripts referencing old paths or binary names
- [x] Verify: `cargo check --workspace`

> **Note (Phase 2 deviations):**
> - Binary names in `[[bin]]` sections were already renamed during Phase 1 (kiki-desktop, kiki-headless, kiki-cli, kiki-elevated-helper, etc.).
> - `intent_definitions/` contained no "jarvis" references — no changes needed.
> - Additional env var `JARVIS_LAUNCHER_VITE_PORT` → `KIKI_LAUNCHER_VITE_PORT` renamed in `scripts/run-e2e-launcher.ps1`.
> - Additional env var `JARVIS_SKIP_DCS_RUNNING_CHECK` → `KIKI_SKIP_DCS_RUNNING_CHECK` renamed in kiki-tools patcher and backup tests.
> - Directory `.jarvis-dev/` renamed to `.kiki-dev/` via `git mv`; `.gitignore` updated accordingly.
> - OpenXR manifest renamed: `JarvisVROverlay.json` → `KikiVROverlay.json`; API layer name `XR_APILAYER_JARVIS_overlay` → `XR_APILAYER_KIKI_overlay`; DLL name `JarvisVROverlay.dll` → `KikiVROverlay.dll`.
> - Installed data paths updated: Windows `%APPDATA%/Jarvis` → `%APPDATA%/Kiki`, Unix `~/.local/share/jarvis` → `~/.local/share/kiki`.
> - Shared memory name updated: `Local\JarvisVROverlay` → `Local\KikiVROverlay`.
> - `desktop/package.json` name `launcher` → `kiki-desktop`; `rio/package.json` name `agent-service` → `kiki-rio`.
> - `CONTRIBUTING.md`, `shared/README.md`, root `package.json` name also updated.
> - `openxr-layer/src/compile_commands.json` and `openxr-layer/build-ninja/compile_commands.json` are CMake build artifacts (not git-tracked) with stale absolute paths — will be regenerated on next CMake build.
> - Verification: `cargo check --workspace` clean, `cargo clippy --workspace --all-targets -- -D warnings` clean, 1567 cargo tests pass (0 failures, excluding `kiki-elevated-helper` which requires Windows admin elevation), `tsc --noEmit` clean, vitest 188/188 pass.

### Phase 3: Documentation — COMPLETE
- [x] Update `AGENTS.md`
- [x] Update `MAP.md`
- [x] Update `CLAUDE.md`
- [x] Update `docs/getting-started.md`
- [x] Update `docs/arch/overview.md`
- [x] Update all design docs that reference old paths/names
- [x] Update `README.md`
- [x] Update CI workflow files (`.github/workflows/ci.yml`, `.github/workflows/docs.yml`):
  - Package names: `naval-aviation-core` → `kiki-core`, etc.
  - Binary artifact paths: `target/debug/naval-aviation-core.exe` → `target/debug/kiki-cli.exe` (CLI binary moved to `kiki-tools`)
  - Working directories: `agent-service` → `rio`
  - IPC smoke test binary path
  - Path triggers for `src/**/*.rs` → `crates/**/*.rs`
  - Path triggers for `agent-service/src/**/*.ts` → `rio/src/**/*.ts`

> **Phase 3 Notes:**
> - All project documentation updated: AGENTS.md, MAP.md, README.md, docs/getting-started.md, docs/arch/overview.md, all 22 design docs, CI workflows, crate-level READMEs, docs/knowledge/, docs/roadmap/, docs/ipc/, docs/vaicom/, docs/tools/, shared/README.md, contracts/fixtures/README.md, tests/README.md.
> - Files intentionally left unchanged: `.omc/`, `.claude/plans/`, `.sisyphus/`, `.context/`, `docs/archive/`, `docs/launcher/_legacy*` (generated/archived/historical files).
> - Verification: `cargo clippy --workspace --all-targets -- -D warnings` clean, 548 cargo tests pass (0 failures, excluding `kiki-elevated-helper` which requires Windows admin elevation), `tsc --noEmit` clean, vitest 188/188 pass.

### Phase 4: Validation
- [x] `cargo clippy --workspace --all-targets -- -D warnings`
- [x] `cargo test --workspace`
- [x] `cd desktop && npx tsc --noEmit`
- [x] `cd desktop && npx vitest run`
- [x] `cd desktop && npx playwright test --config e2e/playwright.config.ts`
- [x] `node scripts/validate-doc-ports.mjs`
- [x] `node scripts/validate-doc-paths.mjs`
- [x] `node scripts/validate-vosk-grammar.mjs`
- [x] IPC smoke test: `powershell scripts/run-ipc-smoke.ps1`
- [x] Contract validation: `cd rio && npm run validate:contracts`
- [x] Manual smoke test: `cargo tauri dev`

> **Phase 4 Notes:**
> - Found and fixed 5 runtime regressions from phases 2-3: stale `naval-aviation-core` in scripts (6 refs / 5 files), stale `agent-service` in Rust runtime (wiring.rs, process.rs), wrong SFX path depth in audio/mod.rs, missing `"tauri"` script in desktop/package.json, Playwright global-setup using npm instead of cargo for Tauri launch.
> - `kiki-elevated-helper` excluded from `cargo test --workspace` (requires Windows admin elevation, has no unit tests — compilation verified by clippy).
> - Verification: clippy clean, 544 cargo tests (0 failures), tsc clean, vitest 188/188, playwright 53/53, IPC smoke pass, doc-ports 86/86, doc-paths 704/704, vosk-grammar 1391/1391, contracts 4/4.

---

## Risks & Mitigations

| Risk | Mitigation |
|---|---|
| Circular deps during split | Dependency graph is strictly acyclic. `kiki-core` is a leaf. `CoreRuntime` lives in `kiki-runtime` (composition root). `kiki-api` uses `dyn ApiRuntime` for runtime decoupling; depends on `kiki-dcs` for DCS data types consumed by WorldModel. |
| `kiki-speech` → `kiki-dcs` coupling via `agent_audio_sender` | `agent_audio_sender.rs` moves to `kiki-runtime`. Clean separation preserved. |
| Tauri config/bundling path breakage | All `tauri.conf.json` path changes documented in detail (see table above). Verified explicitly in Phase 4. |
| Git blame pollution | Use `git mv` for all moves; add `.git-blame-ignore-revs` entry for rename commits. |
| CI/CD breakage | All workflow changes enumerated in Phase 3. Both `ci.yml` and `docs.yml` covered. |
| `kiki-elevated-helper` on Linux | Omitted from workspace members (not listed). Built explicitly on Windows via `cargo build --manifest-path crates/kiki-elevated-helper/Cargo.toml`. |
| `vosk-recognition` silently disabled | Feature owned by `kiki-speech` with `default = ["vosk-recognition"]`. Flows through Cargo default feature resolution — no explicit forwarding needed. Verify in Phase 4. |
| Script/binary name breakage | Phase 2 explicitly covers script updates and binary name changes. |
| Workspace broken mid-migration | Each crate extraction is atomic (move + wire + verify). No broken intermediate states. |

## Rollback Strategy

If any phase hits an unexpected blocker: `git reset --hard` to the last known-good commit on the `feat/project-rename` branch. Since this is a pre-release project with no deployed artifacts, there are no external rollback concerns.

## Decisions

1. **Repo root directory** — Renamed from `jarvis/` to `kiki/` as Phase 0 prerequisite.
2. **Node.js service name** — `kiki-rio` (F-14 Radio Intercept Officer). Directory: `rio/`.
3. **Core split** — Yes. Split into `kiki-core`, `kiki-speech`, `kiki-dcs`, `kiki-api` in a single phase with atomic per-crate extraction.
4. **`CoreRuntime` placement** — `kiki-runtime`, not `kiki-core`. It is the composition root.
5. **`kiki-api` design** — Separate crate using `dyn ApiRuntime` trait for runtime decoupling. Depends on `kiki-core` (types/traits) and `kiki-dcs` (WorldModel consumes DCS data types directly — see 1e deviation note). No dependency on concrete `CoreRuntime`.
6. **`agent_audio_sender` placement** — `kiki-runtime`, not `kiki-speech`. It is networking, not recognition.
7. **Backward compatibility** — None needed. Pre-release project, clean break.
8. **`kiki-core` scope** — Includes application infrastructure (config, logging, persistence) alongside domain logic. Intentional; not worth splitting further at current scale.
9. **`kiki-elevated-helper`** — Omitted from workspace members (Windows-only). No conditional workspace membership.
10. **Orphaned binaries** — `src/cli/` and `src/bin/generate_catalog/` move to `kiki-tools`.

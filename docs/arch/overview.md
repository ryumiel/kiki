# System Architecture Overview

> **Status:** Living document reflecting current implementation state.
> **Last Updated:** November 28, 2026

This document describes the high-level architecture of the Naval Aviation Voice Companion for DCS (VR), codename "Kiki".

`docs/arch/` is the canonical home for current cross-module architecture.
Kiki-authored external-system integration notes are indexed from
[../knowledge/README.md](../knowledge/README.md).

---

## System Overview

### Application roles

The [application-role decision](../adr/application-roles-and-local-administration.md)
separates Frontend presentation, DCS Integration and Rio. The `kiki-frontend`
entrypoint owns the shared shell and native conversation. The `kiki-integration`
entrypoint owns the configuration writer, settings repair and flight runtime.
macOS also exposes the authenticated [local administration](../ipc/integration-admin.md)
endpoint. The [behavior spec](../specs/application-roles-and-lifecycle.md)
owns platform support, settings and lifecycle behavior.

The system follows a **domain crates + runtime wrappers** architecture with a separate AI orchestration service:

1. **Domain and API crates** (`kiki-core`, `kiki-dcs`, `kiki-speech`, `kiki-api`) - Authoritative local logic, telemetry/domain adapters, speech grammars, unified state shaping, and contract-bound HTTP/SSE surfaces.
2. **Platform runtime** (`crates/kiki-runtime/`) - Long-lived supervisor for audio, PTT, speech wiring, DCS/VAICOM ingest, overlay broadcast bootstrap, settings, and bridge services. Compiles without Tauri. Used by both desktop and headless wrappers.
3. **Wrappers and operator entry points** (`kiki-desktop`, `kiki-headless`, `kiki-cli`, `kiki-tools`) - Fixed Tauri Frontend and Integration targets, client-only iOS entry, headless runtime host, and CLI/ops tools.
4. **Rio** (`kiki-rio/`) - Go service managing conversation, provider sessions and tool admission.

On Windows, `kiki-runtime` bootstraps a typed overlay broadcast, the desktop app subscribes to it, and `kiki-vr` provides a Send+Sync `VrOverlayHandle` that renders overlay payloads on a dedicated thread. `kiki-vr` translates `kiki-core` overlay contracts into atlas updates via `kiki-vr-compositor` and publishes them to named shared memory for the OpenXR API layer (`openxr-layer/`).

The iOS entry in `kiki-desktop` initializes only Rio client commands and shared
presentation. The Rust worker connects to the Host over TCP. Native Swift owns
iOS permissions and foreground audio. Rio manages provider sessions, and the
protected native Training module owns the drill on its authoring attachment.
Integration connects to Core and publishes scoped capabilities to Rio. When both peers negotiate the
[World Model exchange](../ipc/rio-voice-v3.md#world-model-exchange), Rio stores
qualified altitude, mission clock, fuel, destination and warning observations.
See the [Rio boundary](rio-boundary.md)
and [remote setup and qualification](../ipc/remote-client.md).

### Crate Roles & Responsibilities

Selected crates with cross-module architectural significance:

| Crate | Role | Key Dependencies |
|-------|------|-----------------|
| `kiki-api` | HTTP/SSE API layer, unified state shaping, `WorldModel` | `kiki-core` |
| `kiki-core` | Domain logic, rules, contracts, intent catalog, overlay abstractions | None from platform layer |
| `kiki-dcs` | DCS-BIOS, DCS Lua, and VAICOM domain adapters and protocol types | `kiki-core` |
| `kiki-speech` | Speech actor, grammars, recipient resolution, recognizer orchestration | `kiki-core` |
| `kiki-runtime` | Runtime supervisor: ingest tasks, audio, PTT, bridge, settings, overlay bootstrap | `kiki-core`, `kiki-dcs`, `kiki-speech`, `kiki-api`, `kiki-vr` (Windows) |
| `kiki-desktop` (Tauri) | Product entrypoints, generated Tauri context and package inputs, client-only iOS library entry | Desktop: `kiki-desktop-app`, `kiki-runtime`, `kiki-tools`; iOS: Tauri and shared client codec/worker |
| `kiki-desktop-app` | Shared non-iOS application assembly in a private Rust library | `kiki-desktop-contracts`, `kiki-runtime`, Tauri |
| `kiki-desktop-contracts` | Rust types shared by the Desktop app and the TypeScript binding exporter | Serde, optional `ts-rs` for type export |
| `kiki-headless` | Headless binary — full runtime without desktop UI | `kiki-runtime`, `kiki-core` |
| `kiki-vr` | VR overlay handle, bridge, settings, profiles | `kiki-core`, `kiki-vr-compositor` |
| `kiki-vr-compositor` | Atlas rendering, zone layout, shared memory | None |
| `kiki-cli` | Runtime-backed command line | `kiki-runtime`, `kiki-core`, `kiki-dcs` |
| `kiki-tools` | VAICOM and DCS operational CLIs and libraries | `kiki-core`, `kiki-dcs` |

`kiki-runtime` defaults to the `audio-hardware`, `gamepad`, and `vosk-recognition` feature set so reduced builds can compile without local device backends when needed.

See [Rust Build and Crate Boundaries](../guidelines/rust-build-and-crate-boundaries.md)
for deciding when to split a crate and verifying the affected build paths.

### Crate Dependency Graph

Arrows point from each non-iOS consumer to selected direct dependencies.

```mermaid
flowchart TD
    subgraph Domain[Domain and API crates]
        KC[kiki-core]
        KD[kiki-dcs]
        KS[kiki-speech]
        KA[kiki-api]
    end

    KR[kiki-runtime]
    KDESK[kiki-desktop]
    KAPP[kiki-desktop-app]
    KCONTRACTS[kiki-desktop-contracts]
    KHEAD[kiki-headless]
    KCLI[kiki-cli]
    KTOOLS[kiki-tools]
    KVR["kiki-vr (Windows only)"]
    KCOMP[kiki-vr-compositor]

    KD --> KC
    KS --> KC
    KA --> KC

    KR --> KC
    KR --> KD
    KR --> KS
    KR --> KA
    KR --> KVR

    KDESK --> KR
    KDESK --> KAPP
    KDESK --> KCONTRACTS
    KAPP --> KR
    KAPP --> KCONTRACTS
    KAPP --> KC
    KAPP --> KTOOLS
    KAPP --> KVR
    KDESK --> KC
    KDESK --> KVR

    KHEAD --> KR
    KHEAD --> KC

    KCLI --> KR
    KCLI --> KC
    KCLI --> KD

    KDESK --> KTOOLS
    KTOOLS --> KC
    KTOOLS --> KD

    KVR --> KC
    KVR --> KCOMP
```

Key invariant: `kiki-core` never depends on `kiki-runtime`. See [ADR-005](../adr/headless-core-composition.md) for rationale.

```mermaid
flowchart LR
    DCS[DCS World]

    subgraph Local[Local runtime surfaces]
        KDESK["kiki-desktop (Tauri wrapper)"]
        KHEAD["kiki-headless (headless wrapper)"]
        KR["kiki-runtime (supervisor, PTT, audio, bridge)"]
        KC["kiki-core (rules, overlays, tool execution)"]
        KA["kiki-api (WorldModel, HTTP, SSE)"]
        KS["kiki-speech (local recognition)"]
        KVR["kiki-vr + kiki-vr-compositor (Windows VR overlay path)"]
    end

    INT["Integration (verified Core client)"]
    RIO["kiki-rio (Go voice service)"]
    XAI["OpenAI or Grok Realtime"]
    OXR[openxr-layer]

    KDESK --> KR
    KHEAD --> KR
    KR --> KC
    KR --> KA
    KR --> KS

    DCS -->|UDP 239.255.50.10:5010 DCS-BIOS| KR
    DCS -->|UDP 33491-33492 / 44111 VAICOM state and events| KR
    DCS -->|Optional TCP :44100 DCS Lua export| KR

    KDESK -->|Integration role| INT
    INT <-->|Verified attachment and tool outcomes| KR
    INT <-->|Scoped publication and calls| RIO
    KDESK <-->|Native voice and playback receipts| RIO
    RIO --> XAI

    KR --> KVR
    KVR -->|SHM Local\\KikiVROverlay| OXR
```

Layout: Configurable 3x3 zone-based placement on a virtual cylinder. See [VR Widget Zone Layout](../../crates/kiki-vr/vr-widget-zone-layout.md).

*`44100` is an optional DCS Lua export channel. The Core connects as a TCP client to a DCS-hosted server; comm/Jester command control over this channel is legacy and not used in current `vaicom_mode`.

---

## Two-Lane Behavior Model

The system uses a **two-lane architecture** to balance reliability with AI capabilities. The **CoreRuntime** (integrated into the Kiki App) handles the Local Lane, while **Rio** handles the AI Lane.

| Lane | Purpose | Characteristics |
|------|---------|-----------------|
| **Local Lane** | Safety/latency-critical | Deterministic, works offline, hard-realtime |
| **AI Lane** | Natural dialogue, coaching | Cloud-dependent, best-effort latency |

Recognition responsibility is split: local Vosk sessions remain the default path for all PTT slots, while the AI lane augments or takes over only when the local path cannot confidently resolve the utterance.

**Local Lane** (Core Library) handles:
- Checklist triggers and execution
- On-speed AOA coaching callouts
- Rate-limited warnings
- Blocked reason generation
- Primary structured speech recognition and grammar-based intent extraction via Vosk

**AI Lane** (Rio) handles conversation turns, provider media and tool admission.
Integration interprets simulator context and forwards eligible calls to Core.
Core validates and executes them. The native Training owner advances its drill
from accepted results and playback receipts independently of Core.

In General and shared DCS, Rio can search the same registered
[Primary Memory](../specs/rio-memory-sources.md#primary-recall). Secondary
sources and prior answers keep their own access limits. An explicit
conversational problem report creates one local Markdown entry classified
as `feedback`. Synchronizing it requires a user request. The dedicated
[Feedback form](../specs/feedback.md#shared-outbox) still uses the Outbox.

## Persistent Runtime Orchestration

The runtime is a long-lived service boundary shared by the desktop and headless wrappers. `kiki-runtime` supervises the persistent tasks that keep the system alive until explicit shutdown:

- DCS-BIOS ingest and reconciliation into `kiki-api::WorldModel`
- VAICOM state and event listeners
- Optional DCS Lua client ingest
- WebSocket command IPC and HTTP/SSE state surfaces
- Speech, audio, PTT, and overlay wiring

`kiki-runtime` feeds telemetry data to `kiki-api::WorldModel`, whose `snapshot_v2` is the single authoritative state for rules, HTTP/SSE publication, and radio-context resolution. `CoreRuntime` does not maintain its own snapshot (see [ADR-018](../adr/bios-telemetry-state-ownership.md)). Rio disconnects, transient source loss, or client resyncs are expected connection churn; they do not define the runtime lifecycle. Bounded channels and reconnect-safe state publication keep external consumers from stalling the runtime itself.

DCS-BIOS subscription deltas use the Core-owned catalog boundary: runtime supplies
the loaded DCS adapter, API owns the subscription lifecycle, and the adapter owns
memory decoding. See [Control Catalog Boundary](../adr/control-catalog-boundary.md).

---

## Data Flow

```mermaid
flowchart LR
    BIOS[DCS-BIOS UDP multicast]
    LUA[Optional DCS Lua TCP export]
    VAICOM[VAICOM state and events]
    RT[kiki-runtime ingest tasks]
    WM[kiki-api::WorldModel]
    SNAP[kiki-core::ContextSnapshotV2]
    CORE["kiki-runtime::CoreRuntime (rules, checklists, tool bridge)"]
    API[HTTP/SSE publication and radio context]

    BIOS --> RT
    LUA --> RT
    VAICOM --> RT
    RT --> WM
    WM -->|snapshot_v2| SNAP
    SNAP --> CORE
    WM --> API
```

**Additional Data Paths:**
- **DCS Lua TCP (port 44100)**: Optional high-fidelity telemetry/events feed from a DCS export script. The Core connects as a TCP **client** to `127.0.0.1:44100` (DCS hosts the TCP server). **Legacy note**: Older iterations used this channel for comm/Jester command control; current `vaicom_mode` uses VAICOM UDP for comm automation and Jester execution.
- **Lua Telemetry Data Flow**: 
  - **Source**: DCS Lua TCP adapter → `TelemetryPayload` (`crates/kiki-dcs/src/dcs_lua/protocol.rs`).
  - **Path**: `TelemetryPayload` → `lua_payload_to_snapshot()` (`crates/kiki-dcs/src/dcs_lua/mod.rs`) → `WorldModel::update_from_lua()` → `merge_lua()` → `ContextSnapshotV2` fields.
  - **Source Mapping & Priority**:

    | Field Category | Source Priority | Notes |
    |----------------|-----------------|-------|
    | **Lua Exclusive** | Lua only | `afterburner_l/r`, engine actuals, identity, armament, fuel totals |
    | **BIOS Exclusive** | BIOS only | Engine indicated (RPM/TIT), systems, controls, warnings |
    | **Overwrites** | Lua > BIOS | `radar_alt_ft` (Lua always overwrites BIOS) |
    | **Fallbacks** | BIOS > Lua | `altitude_ft` (Lua `altitude_ft_fallback` only writes if BIOS is `None`) |
    | **Shared** | Last-writer-wins | `ias_kts`, `vs_fpm`, `mach_number` |

- **VAICOM Adapter**: State and event listeners on ports 33491-33492, 44111. Enables comm menu automation, message interception with enriched events, and terrain-specific radio presets (Sinai, Kola). See [crates/kiki-dcs/src/vaicom/README.md](../../crates/kiki-dcs/src/vaicom/README.md).
- **V2 Data Flow**: `kiki-api::WorldModel` is the reconciliation point for external sources and carries `snapshot_v2`, the authoritative published world model. It provides a logically sectioned model (Kinematics, Engine, Fuel, Controls, etc.) with improved multi-source reconciliation. The original `ContextSnapshot` (v1) is deprecated and retained only for internal phase heuristics. Matching BIOS and reconstructed gauges are installed before deriving phase. The phase heuristic consumes compatible, available primary flap categories from reconstruction; managed invalid or intermediate indications provide no flap evidence. Legacy snapshots without reconstruction ownership retain their existing raw-flap behavior. Gauge expiry withdraws flap evidence before phase derivation, including Lua updates and publication between timeout ticks. Existing phase thresholds and checklist rules remain unchanged.

For the stable source-reconciliation and state-streaming boundary, see [Unified DCS Data Plane](unified-dcs-data-plane.md).


---

## Audio Playback Pipeline

The Core uses a lane-based `AudioMixer` to support simultaneous playback of multiple audio sources through a single `cpal` output stream. See [Audio Mixer Design](../../crates/kiki-runtime/audio-mixer.md) for detailed lane specifications.

```mermaid
flowchart LR
    RIO_AUDIO["rio audio frames (Rio lane, 24k PCM16)"]
    SFX["SFX bank (SFX lane, pre-resampled)"]
    SYSTEM["Voice samples (System lane, pre-resampled)"]
    MIX["AudioMixer (sum + clamp)"]
    CPAL[cpal output stream]

    RIO_AUDIO --> MIX
    SFX --> MIX
    SYSTEM --> MIX
    MIX --> CPAL
```

Key design decisions:
- **AudioMixer (mixer.rs)**: Manages 3 fixed lanes (Rio, SFX, System) with per-lane volume control.
- **Rio Lane**: Plays binary WebSocket frames from Rio. The writer resamples 24 kHz PCM16 to f32 at device rate and pushes into an unbounded `VecDeque`. A dedicated `rio-audio-drain` thread paces delivery by feeding the SPSC `HeapRb` ring buffer with backpressure (parks when full), decoupling TTS write rate from CPAL pull rate and ensuring zero sample drops. Ring buffer capacity is 48K samples (~1s at 48 kHz; actual duration depends on the output device rate).
- **SFX Lane**: Plays pre-loaded sound effects (PTT clicks, UI feedback). SFX are pre-resampled at load time; samples push directly to the SPSC ring buffer (no drain thread).
- **System Lane**: Plays voice samples for settings verification. Pre-resampled at decode time; samples push directly to the SPSC ring buffer (no drain thread).
- **Volume Control**: Per-lane volume (0.0-1.0) is multiplied by the master `output_volume` setting. Volume is stored in `AtomicU32` for lock-free reads in the callback.
- **Lock-free callback**: The CPAL output callback uses `try_pop()` on each lane's SPSC `HeapRb` consumer with zero mutex acquisitions per frame. Silence (0.0) is filled on underrun.

## Speech Recognition Pipeline

The speech recognition pipeline handles PTT-driven intent recognition, transforming pilot voice input into structured intents for execution.

```mermaid
flowchart TD
    PRESS[PTT press on TX1, TX2, TX3, or TX4]
    SETUP["Drain stale chunks; SpeechHandle.press; feed preroll"]
    STREAM["BridgeClient.start_capture with 24 kHz audio chunks"]
    VOSK["Vosk speech actor (primary path)"]
    WS["Optional Audio WS :8080 (non-blocking forwarding)"]
    RELEASE[PTT release]
    FINALIZE[SpeechHandle.release]
    DECIDE{Local result sufficient?}
    LOCAL[Dispatch intent locally]
    FALLBACK[rio fallback / AI lane]

    PRESS --> SETUP --> STREAM
    STREAM --> VOSK
    STREAM --> WS
    STREAM --> RELEASE --> FINALIZE --> DECIDE
    DECIDE -->|Yes| LOCAL
    DECIDE -->|No or fallback| FALLBACK
```

Key design decisions:
- **Vosk-first for all channels**: All PTT TX slots (TX1/TX2 Radio, TX3 ICS, TX4 System+Agent) route through local Vosk recognition. ICS resolves with Crew grammar, System+Agent with System grammar. Rio is an optional fallback, not required for intent recognition.
- **Fallback boundary**: WS forwarding to rio is best-effort and non-blocking. The local path remains authoritative when it produces a confident structured result; rio handles low-confidence or fallback sessions.
- **Decoupled audio capture**: `BridgeClient.start_capture()` spawns the audio producer independently of the WebSocket connection. Audio always flows to the speech actor; WS streaming is toggled via a shared `Arc<Mutex<Option<Sender>>>` without stopping the producer.
- **Backend factory in core**: `speech::create_default_backend()` creates the recognizer backend using core configuration. The desktop shell never imports backend types directly — this eliminates the layer violation.
- **SpeechHandle actor** (`speech/actor.rs`): Owns live PTT session lifecycle and exposes async `press/release` plus non-blocking bounded audio enqueue for callback-rate ingestion.
- **Authoritative timeout terminal signaling** (`crates/kiki-speech/src/actor.rs` → `crates/kiki-runtime/src/ptt/event_loop.rs`): When session timeout auto-finalizes, the actor publishes a terminal timeout event (`session_id`, cause, in-process monotonic timestamp). The PTT loop consumes this as the authoritative boundary for immediate timeout overlay/SFX feedback and exactly-once timeout classification.
- **Configurable speech session timeout** (`crates/kiki-runtime/src/settings.rs`, `crates/kiki-runtime/src/wiring.rs`): Session timeout is settings-backed (`speech_session_timeout_secs`) with default `20`, min `5`, max `120`, applied during `SpeechHandle` construction.
- **Dynamic radio session grammar** (`speech/radio_session.rs`): For radio contexts, core builds per-session structured grammar variants (`<message>`, `<recipient> <message>`, `<recipient> <sender> <message>`) and starts recognition via structured session API. The `build_radio_session_start_config()` orchestrator is decomposed into private helpers (`build_recipient_prefixes`, `build_sender_prefixes`, `build_class_grammar_phrases`, `build_require_explicit_recipient`). All addressing policy evaluation (template resolution, explicit-recipient requirements, sender-prefix filtering) is delegated to methods on `AddressingPolicy` in `speech/addressing_policy.rs` — `radio_session.rs` never pattern-matches on policy fields directly.
- **Numbered callsign normalization** (`speech/callsign.rs`): Callsign parsing is centralized into `base_token + numeric_suffix` with shared helpers for grammar expansion and parser suffix consumption. ICAO/plain variants (for example, `tree/three`, `fife/five`, `niner/nine`) are normalized consistently. **Canonical suffix format**: Suffix comparisons use digits-only canonicalization so DCS variants like `uzi21`, `uzi 21`, and `uzi 2-1` match. **Risk note**: This intentionally treats `"2-1"` and `"21"` as equivalent; execution uses `payload.recipient` (real on-frequency callsign). See [../../crates/kiki-speech/radio-session-grammar.md](../../crates/kiki-speech/radio-session-grammar.md).
- **Grammar/parser split for prefixes** (`speech/radio_session.rs`): Grammar prefixes include bounded numbered variants derived from the current radio context; parser-known prefixes remain base tokens and resolver tokens to avoid over-broad parsing.
- **Shared structured payload assembly** (`speech/structured_payload.rs`): Core and the desktop app use one builder so `payload.recipient` remains the exact recipient callsign while `recipient_class` is carried separately. Ambiguous recipient matches are flagged for safe fallback.
- **Ambiguity-safe recipient handling** (`crates/kiki-api/src/world_model/types.rs`): Radio context tracks `recipients_on_frequency`; when more than one recipient matches, structured recognition requires explicit recipient token (no silent `.first()` targeting).
- **RecognitionOrchestrator** (`speech/orchestrator.rs`): Owns backend interaction logic/state machine (partial polling + grammar swap) in actor-owned execution context.
- **CommandParser** (`speech/command_parser.rs`): Parses structured utterances (e.g., "set altimeter two niner niner two") into command slots for universal mode operations.
- **Recipient Resolver** (`speech/recipient_resolver.rs`): Resolves target recipients from pilot utterances using RadioContext and active frequency state.
- **RadioContext** (`crates/kiki-api/src/world_model/types.rs`): Struct containing current radio state, frequency mappings, and recipient resolution context. The `resolve_radio_context()` method computes the active context from WorldModel state.

Implementation note:
- Numbered recipient/sender forms such as `arco one one` and `colt one` are supported in dynamic radio sessions. See [../../crates/kiki-speech/radio-session-grammar.md](../../crates/kiki-speech/radio-session-grammar.md) for normalization and disambiguation details.

For universal-mode details, see [Speech Module Architecture](../../crates/kiki-speech/architecture.md).

## VR Overlay Pipeline

On Windows, the Core produces overlay events (`OverlayPayload`) which are rendered into a VR-ready atlas and published to shared memory for the OpenXR API layer. The `kiki-vr` crate owns the VR runtime, isolating `!Send` COM/DirectWrite dependencies from the async Tauri context.

```mermaid
flowchart TD
    EMIT["kiki-core::Overlay::emit"]
    BROAD["broadcast::channel(64) bootstrapped by kiki-runtime"]
    DESK[Desktop overlay subscriber]
    HANDLE["VrOverlayHandle::send via sync_channel(64)"]
    THREAD[Dedicated VR thread]
    UPDATE[VrOverlay::update and tick]
    BRIDGE["VrBridge: zone layout, FIFO eviction, atlas render"]
    SHM["Shared memory Local\\KikiVROverlay (four-slot, protocol v4)"]
    OXR[openxr-layer consumer]
    HEALTH["250 ms tick: auto-dismiss and health refresh"]

    EMIT --> BROAD --> DESK --> HANDLE --> THREAD --> UPDATE --> BRIDGE --> SHM --> OXR
    UPDATE --> HEALTH
```

Key design decisions:
- **Runtime fan-out**. The diagram follows Core's `Overlay::emit()` path. PTT also publishes subtitles directly to the same `broadcast::channel<OverlayPayload>(64)` in `kiki-runtime`. See [overlay channel ownership](vr-system.md#8-overlay-channel-ownership) for the transition to Integration.
- **kiki-vr crate** (`crates/kiki-vr/`): Standalone workspace crate containing `VrOverlayHandle`, `VrOverlay`, `VrBridge`, and `VrSettings`. Windows-only VR code is `cfg(windows)`-gated.
- **VrOverlayHandle**: Send+Sync wrapper that spawns a dedicated thread for `VrOverlay` (which is `!Send` due to COM). Uses bounded `sync_channel(64)` with backpressure (drops on full). Implements `Drop` for graceful shutdown via channel disconnect + thread join.
- **VrBridge**: Translates `OverlayPayload` into `VrWidget` entries, manages zone-based layout (9-anchor grid), enforces FIFO eviction and global widget caps, renders to a 2048x2048 RGBA atlas via DirectWrite, and publishes to shared memory.
- **Shared memory**: Four-slot frame buffer with per-role consumer reservations (protocol v4) at `Local\KikiVROverlay`. See [VR overlay SHM IPC](../ipc/vr-overlay-shmem.md).

See [VR Widget Zone Layout](../../crates/kiki-vr/vr-widget-zone-layout.md) for zone configuration and [kiki-vr-compositor](../../crates/kiki-vr-compositor/README.md) for atlas rendering internals.

## Authoritative Resources

- **Communication Protocol**: See [IPC Documentation](../ipc/core-rio.md) for WebSocket and JSON schema details.
- **Unified DCS Data Plane**: See [unified-dcs-data-plane.md](unified-dcs-data-plane.md) for Core-owned source reconciliation, state snapshotting, and SSE stream semantics.
- **VR Overlay Shared Memory**: See [VR overlay SHM IPC](../ipc/vr-overlay-shmem.md) for the atlas + layout shared memory protocol.
- **HTTP REST API**: Port 7201 provides `/health`, `/v1/state`, `/v1/command`, `/v1/stream` (SSE), `/v1/transcripts`, and `/v1/briefing` endpoints. See `crates/kiki-api/src/server.rs`.
- **Audio Streaming**: See [Desktop -> Rio Audio](../ipc/desktop-rio-audio.md) for PTT-gated audio streaming with channel context.
- **Authoritative Contracts**: All message fields are defined in [contracts/](../../contracts/). Notable new contracts include [Unified State](../../contracts/unified-state.schema.json), [Stream Frame](../../contracts/stream-frame.schema.json), [Transcripts Response](../../contracts/transcripts-response.schema.json), and [Briefing Response](../../contracts/briefing-response.schema.json). **Do not restate schema fields here.**
- **VAICOM Adapter**: Module entry and local ownership docs are in [crates/kiki-dcs/src/vaicom/README.md](../../crates/kiki-dcs/src/vaicom/README.md).
- **Rio Boundary**: See [rio-boundary.md](rio-boundary.md) for the contract between Core and Rio.
- **IPC Authentication**: All IPC endpoints require a startup-generated auth token except `/health`. See [IPC Authentication](../ipc/core-rio.md#ipc-authentication) and [ADR-011](../adr/ipc-authentication.md). Override with `KIKI_IPC_TOKEN` env var.
- **Core WebSocket Port**: The canonical port for Core is `7200`.
- **Native voice** uses the [Rio voice protocol](../ipc/rio-voice-v3.md). The [desktop audio socket](../ipc/desktop-rio-audio.md) on port `8080` is a separate compatibility surface.

---

## Long-term Vision

- VR overlay via OpenXR layer (implemented in `openxr-layer/`)
- Additional aircraft support (F/A-18C, F-16C)
- Multi-player/wingman coordination
- AI personality customization

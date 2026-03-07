# System Architecture Overview

> **Status:** Living document reflecting current implementation state.
> **Last Updated:** March 7, 2026 (AFDS architecture promotion pass)

This document describes the high-level architecture of the Naval Aviation Voice Companion for DCS (VR), codename "Kiki".

`docs/arch/` is the canonical home for current cross-module architecture.
Repo-authored supporting investigations and appendices are indexed from
[../knowledge/README.md](../knowledge/README.md), even though a few legacy
deep dives still remain under `docs/arch/` during incremental cleanup.

---

## System Overview

The system follows a **Library + wrappers architecture** with a separate AI orchestration service:

1. **Unified Core Library** (`crates/`) - Authoritative local logic handling DCS telemetry, context management, rule evaluation, and tool execution.
   - Wrapped by **Kiki App** (Tauri GUI in `crates/kiki-desktop/src/`).
   - Wrapped by **Headless CLI** (binary in `crates/kiki-tools/src/cli/`).
   - Wrapped by **Headless Runtime** (`crates/kiki-headless/`) — full flight assistant without desktop UI.
2. **Platform Services** (`crates/kiki-runtime/`) - Runtime services (audio, PTT, speech wiring, bridge, settings, supervisor) extracted from the launcher. Compiles without Tauri. Used by both the launcher and headless binary.
3. **Agent Service** (`rio/`) - Node/TypeScript service handling voice agent, intent recognition, and AI orchestration.

On Windows, the `kiki-vr` crate provides a Send+Sync `VrOverlayHandle` that manages VR overlay rendering on a dedicated thread. It receives overlay payloads from the Core via the launcher, renders them to an atlas using `kiki-vr-compositor`, and publishes the result to named shared memory for the OpenXR API layer (`openxr-layer/`).

### Crate Roles & Responsibilities

| Crate | Role | Key Dependencies |
|-------|------|-----------------|
| `kiki-core` (lib), `kiki-cli` (bin) | Domain logic, context, rules, speech recognition, CLI | None from platform layer |
| `kiki-runtime` | Runtime services: audio, PTT, bridge, settings, wiring | `kiki-core`, `kiki-vr` (Windows) |
| `kiki-desktop` (Tauri) | Desktop GUI shell, Tauri command wrappers | `kiki-runtime`, `kiki-core` |
| `kiki-headless` | Headless binary — full runtime without desktop UI | `kiki-runtime`, `kiki-core` |
| `kiki-vr` | VR overlay handle, bridge, settings, profiles | `kiki-vr-compositor` |
| `kiki-vr-compositor` | Atlas rendering, zone layout, shared memory | None |
| `kiki-tools` | CLI tools (VAICOM patcher, DCS backup) | `kiki-core` |

### Crate Dependency Graph

```
kiki-core (lib) / kiki-cli (bin)   kiki-vr        kiki-vr-compositor    kiki-tools
        ^           ^                  ^                  ^
        |           |                  |                  |
        |           +---+--------------+------------------+
        |               |
        |        kiki-runtime
        |           ^          ^
        |           |          |
        |      kiki-desktop    kiki-headless
        |      (Tauri)         (headless binary)
        |
        +--- kiki-cli binary stays here (no kiki-runtime dep)
```

Key invariant: `kiki-core` never depends on `kiki-runtime`. See [ADR-005](../adr/adr-005-headless-core-mode.md) for rationale.

```
┌─────────────────────────────────────────────────────────────────────────────┐
│                              Kiki App (Tauri)                               │
│  ┌───────────────────────────────────────────────────────────────────────┐  │
│  │                            Core Library                               │  │
│  │   (DCS-BIOS, VAICOM, Context, Rules, Checklists, CoreRuntime)         │  │
│  └───────────────────▲──────────────────────────────────────▲────────────┘  │
│                      │                                      │               │
│  ┌───────────────────┴──────────────────────────────────────┘               │
│  │  PTT Subsystem (gilrs joystick → SpeechHandle → dispatch_tool_request)   │
│  └───────────────────┬─────────────────────────────────────────────────────┘│
└──────────────────────┼──────────────────────────────────────┼───────────────┘
                       │                                      │
        ┌──────────────┼──────────────┐                       │
        │              │              │                       │
   WS:7200        HTTP:7201      WS:7210              UDP:5010 (Multicast)
   (JSON IPC)   (REST + SSE)   (Agent WS)                      │
        │              │              │                       ▼
        ▼              ▼              ▼                       ▼
┌─────────────────────────────┐               ┌─────────────────────────────┐
│     Agent Service           │               │        DCS World            │
│     (AI/Voice)              │               │        (DCS-BIOS)           │
│                             │               │        (VAICOM Lua)         │
│                             │               │        (DCS Lua TCP:44100*) │
└──────────────┬──────────────┘               └─────────────────────────────┘
               │
               ▼
┌─────────────────────────────┐
│    LiveKit + xAI Grok       │
│    (Realtime Voice)         │
└─────────────────────────────┘

Audio Streaming: WS:8080 (PTT-gated audio from Launcher to Agent)

VR Overlay (Windows): Core → Launcher → kiki-vr → SHM Local\\KikiVROverlay → openxr-layer
Layout: Configurable 3x3 zone-based placement on a virtual cylinder. See [VR Widget Zone Layout](../knowledge/vr-widget-zone-layout.md).
```

*`44100` is an optional DCS Lua export channel. The Core connects as a TCP client to a DCS-hosted server; comm/Jester command control over this channel is legacy and not used in current `vaicom_mode`.

---

## Two-Lane Behavior Model

The system uses a **two-lane architecture** to balance reliability with AI capabilities. The **CoreRuntime** (integrated into the Kiki App) handles the Local Lane, while the **Agent Service** handles the AI Lane.

| Lane | Purpose | Characteristics |
|------|---------|-----------------|
| **Local Lane** | Safety/latency-critical | Deterministic, works offline, hard-realtime |
| **AI Lane** | Natural dialogue, coaching | Cloud-dependent, best-effort latency |

**Local Lane** (Core Library) handles:
- Checklist triggers and execution
- On-speed AOA coaching callouts
- Rate-limited warnings
- Blocked reason generation

**AI Lane** (Agent Service) handles:
- Voice transcription (STT)
- Intent recognition and slot extraction
- Comm phrasing and grading
- Tool call decisions

## Persistent Runtime Orchestration

The runtime is a long-lived service boundary shared by the desktop and headless wrappers. `kiki-runtime` supervises the persistent tasks that keep the system alive until explicit shutdown:

- DCS-BIOS ingest and reconciliation into the Core world model
- VAICOM state and event listeners
- Optional DCS Lua client ingest
- WebSocket command IPC and HTTP/SSE state surfaces
- Speech, audio, PTT, and overlay wiring

All source updates reconcile into the Core-owned `WorldModel` and `ContextSnapshotV2` before tool execution or client publication. Agent disconnects, transient source loss, or client resyncs are expected connection churn; they do not define the runtime lifecycle. Bounded channels and reconnect-safe state publication keep external consumers from stalling the runtime itself.

---

## Data Flow

```
DCS World                                     Kiki App (Core Library)
    │                                                │
    ▼                                                ▼
┌─────────────┐                              ┌─────────────────┐
│  DCS-BIOS   │──UDP multicast──────────────►│   UdpListener   │
│  Export.lua  │  239.255.50.10:5010          └────────┬────────┘
│             │                                       │
└─────────────┘                                       ▼
                                                ┌─────────────────┐
                                                │  DcsBiosParser  │
                                                │  (sync+frames)  │
                                                └────────┬────────┘
                                                         │
                                                         ▼
                                                 ┌─────────────────┐
                                                 │   WorldModel    │◄──VAICOM State/Events
                                                 │ (unified state) │
                                                 └────────┬────────┘
                                                          │
                                                          ▼
                                                 ┌─────────────────┐
                                                 │  ContextSnapshotV2
                                                 │ (Authoritative)
                                                 └─────────────────┘

```

**Additional Data Paths:**
- **DCS Lua TCP (port 44100)**: Optional high-fidelity telemetry/events feed from a DCS export script. The Core connects as a TCP **client** to `127.0.0.1:44100` (DCS hosts the TCP server). **Legacy note**: Older iterations used this channel for comm/Jester command control; current `vaicom_mode` uses VAICOM UDP for comm automation and Jester execution.
- **Lua Telemetry Data Flow**: 
  - **Source**: DCS Lua TCP adapter → `TelemetryPayload` (`crates/kiki-dcs/src/dcs_lua/protocol.rs`).
  - **Path**: `WorldModel::update_from_lua_telemetry()` → `update_lua_sections()` → `ContextSnapshotV2` fields.
  - **Source Mapping & Priority**:

    | Field Category | Source Priority | Notes |
    |----------------|-----------------|-------|
    | **Lua Exclusive** | Lua only | `afterburner_l/r`, engine actuals, identity, armament, fuel totals |
    | **BIOS Exclusive** | BIOS only | Engine indicated (RPM/TIT), systems, controls, warnings |
    | **Overwrites** | Lua > BIOS | `radar_alt_ft` (Lua always overwrites BIOS) |
    | **Fallbacks** | BIOS > Lua | `altitude_ft` (Lua `altitude_ft_fallback` only writes if BIOS is `None`) |
    | **Shared** | Last-writer-wins | `ias_kts`, `vs_fpm`, `mach_number` |

- **VAICOM Adapter**: State and event listeners on ports 33491-33492, 44111. Enables comm menu automation, message interception with enriched events, and terrain-specific radio presets (Sinai, Kola). See [crates/kiki-dcs/src/vaicom/README.md](../../crates/kiki-dcs/src/vaicom/README.md).
- **V2 Data Flow**: The system has migrated to `ContextSnapshotV2` as the authoritative world model. It provides a logically sectioned model (Kinematics, Engine, Fuel, Controls, etc.) with improved multi-source reconciliation. The original `ContextSnapshot` (v1) is deprecated and used only for internal phase heuristics.

For the stable source-reconciliation and state-streaming boundary, see [Unified DCS Data Plane](unified-dcs-data-plane.md).


---

## Audio Playback Pipeline

The Core uses a lane-based `AudioMixer` to support simultaneous playback of multiple audio sources through a single `cpal` output stream. See [Audio Mixer Design](../knowledge/audio-mixer.md) for detailed lane specifications.

```
Agent Service           SFX Bank            Voice Samples
(Agent Lane)           (SFX Lane)           (System Lane)
     │                     │                     │
     ▼                     ▼                     ▼
┌──────────────┐      ┌──────────────┐      ┌──────────────┐
│  Agent Lane  │      │   SFX Lane   │      │ System Lane  │
│ (24k PCM16)  │      │ (48k Opus)   │      │ (48k Opus)   │
└──────┬───────┘      └──────┬───────┘      └──────┬───────┘
       │                     │                     │
       └───────────┬─────────┴───────────┬─────────┘
                   │                     │
                   ▼                     ▼
             Sum + Clamp  ───────────►  cpal Output
```

Key design decisions:
- **AudioMixer (mixer.rs)**: Manages 3 fixed lanes (Agent, SFX, System) with per-lane volume control.
- **Agent Lane**: Plays binary WebSocket frames from rio (agent service). Resampled at runtime from 24kHz to device rate using `rubato::SincFixedIn`.
- **SFX Lane**: Plays pre-loaded sound effects (PTT clicks, UI feedback). SFX are pre-resampled at load time to minimize callback latency.
- **System Lane**: Plays voice samples for settings verification. Pre-resampled at decode time.
- **Volume Control**: Per-lane volume (0.0-1.0) is multiplied by the master `output_volume` setting.
- **Non-blocking**: All playback methods return immediately; mixing happens in the high-priority `cpal` audio callback.

## Speech Recognition Pipeline

The speech recognition pipeline handles PTT-driven intent recognition, transforming pilot voice input into structured intents for execution.

```
PTT Press (any TX slot: TX1/TX2 Radio, TX3 ICS, TX4 System+Agent)
    │
    ├─► drain_pending_chunks() — discard stale audio from prior sessions
    ├─► SpeechHandle.press() — begin recognition session
    ├─► Feed preroll samples to Vosk
    ├─► BridgeClient.start_capture() — audio producer
    ├─► chunk_observer → SpeechHandle.push_audio_chunk_24k() (bounded try_send)
    └─► Background WS connect to Agent Service (optional, non-blocking)
    │
Audio chunks → Speech actor queue (Vosk path) + optional WS forwarding
    │
PTT Release → SpeechHandle.release()
    │
    ▼
Dispatch to intent execution or fallback handling
```

Key design decisions:
- **Vosk-first for all channels**: All PTT TX slots (TX1/TX2 Radio, TX3 ICS, TX4 System+Agent) route through local Vosk recognition. ICS resolves with Crew grammar, System+Agent with System grammar. Agent Service is an optional fallback, not required for intent recognition.
- **Decoupled audio capture**: `BridgeClient.start_capture()` spawns the audio producer independently of the WebSocket connection. Audio always flows to the speech actor; WS streaming is toggled via a shared `Arc<Mutex<Option<Sender>>>` without stopping the producer.
- **Backend factory in core**: `speech::create_default_backend()` creates the recognizer backend using core configuration. The launcher never imports backend types directly — this eliminates the layer violation.
- **SpeechHandle actor** (`speech/actor.rs`): Owns live PTT session lifecycle and exposes async `press/release` plus non-blocking bounded audio enqueue for callback-rate ingestion.
- **Authoritative timeout terminal signaling** (`speech/actor.rs` → `ui-desktop/ptt/event_loop.rs`): When session timeout auto-finalizes, the actor publishes a terminal timeout event (`session_id`, cause, in-process monotonic timestamp). The PTT loop consumes this as the authoritative boundary for immediate timeout overlay/SFX feedback and exactly-once timeout classification.
- **Configurable speech session timeout** (`ui-desktop/settings.rs`, `ui-desktop/wiring.rs`): Session timeout is settings-backed (`speech_session_timeout_secs`) with default `20`, min `5`, max `120`, applied during `SpeechHandle` construction.
- **Dynamic radio session grammar** (`speech/radio_session.rs`): For radio contexts, core builds per-session structured grammar variants (`<message>`, `<recipient> <message>`, `<recipient> <sender> <message>`) and starts recognition via structured session API. The `build_radio_session_start_config()` orchestrator is decomposed into private helpers (`build_recipient_prefixes`, `build_sender_prefixes`, `build_class_grammar_phrases`, `build_require_explicit_recipient`). All addressing policy evaluation (template resolution, explicit-recipient requirements, sender-prefix filtering) is delegated to methods on `AddressingPolicy` in `speech/addressing_policy.rs` — `radio_session.rs` never pattern-matches on policy fields directly.
- **Numbered callsign normalization** (`speech/callsign.rs`): Callsign parsing is centralized into `base_token + numeric_suffix` with shared helpers for grammar expansion and parser suffix consumption. ICAO/plain variants (for example, `tree/three`, `fife/five`, `niner/nine`) are normalized consistently. **Canonical suffix format**: Suffix comparisons use digits-only canonicalization so DCS variants like `uzi21`, `uzi 21`, and `uzi 2-1` match. **Risk note**: This intentionally treats `"2-1"` and `"21"` as equivalent; execution uses `payload.recipient` (real on-frequency callsign). See [.context/callsign-numbered-prefix-normalization.md](../../.context/callsign-numbered-prefix-normalization.md).
- **Grammar/parser split for prefixes** (`speech/radio_session.rs`): Grammar prefixes include bounded numbered variants derived from the current radio context; parser-known prefixes remain base tokens and resolver tokens to avoid over-broad parsing.
- **Shared structured payload assembly** (`speech/structured_payload.rs`): Core and launcher use one builder so `payload.recipient` remains the exact recipient callsign while `recipient_class` is carried separately. Ambiguous recipient matches are flagged for safe fallback.
- **Ambiguity-safe recipient handling** (`crates/kiki-api/src/world_model/types.rs`): Radio context tracks `recipients_on_frequency`; when more than one recipient matches, structured recognition requires explicit recipient token (no silent `.first()` targeting).
- **RecognitionOrchestrator** (`speech/orchestrator.rs`): Owns backend interaction logic/state machine (partial polling + grammar swap) in actor-owned execution context.
- **CommandParser** (`speech/command_parser.rs`): Parses structured utterances (e.g., "set altimeter two niner niner two") into command slots for universal mode operations.
- **Recipient Resolver** (`speech/recipient_resolver.rs`): Resolves target recipients from pilot utterances using RadioContext and active frequency state.
- **RadioContext** (`crates/kiki-api/src/world_model/types.rs`): Struct containing current radio state, frequency mappings, and recipient resolution context. The `resolve_radio_context()` method computes the active context from WorldModel state.

Implementation note:
- Numbered recipient/sender forms such as `arco one one` and `colt one` are supported in dynamic radio sessions. See [.context/callsign-numbered-prefix-normalization.md](../../.context/callsign-numbered-prefix-normalization.md) for normalization and disambiguation details.

For universal mode details, see [Structured Commands](../design/structured-commands.md).

## VR Overlay Pipeline

On Windows, the Core produces overlay events (`OverlayPayload`) which are rendered into a VR-ready atlas and published to shared memory for the OpenXR API layer. The `kiki-vr` crate owns the VR runtime, isolating `!Send` COM/DirectWrite dependencies from the async Tauri context.

```
CoreRuntime (Overlay::emit)
     │
     ▼ broadcast::channel(64)
Launcher (overlay subscriber)
     │
     ▼ VrOverlayHandle::send() — bounded sync_channel(64)
Dedicated VR Thread (kiki-vr)
     │
     ├─► VrOverlay::update(payload)
     │       └─► VrBridge: OverlayPayload → VrWidget
     │               ├─ Zone assignment (3x3 grid)
     │               ├─ FIFO eviction + auto-dismiss
     │               ├─ Atlas render (DirectWrite/Direct2D)
     │               └─ ShmProducer publish (triple-buffered)
     │
     └─► VrOverlay::tick() every 250ms
             └─► Auto-dismiss expired widgets, re-render
```

Key design decisions:
- **Core is sole overlay producer**: All overlay events originate from `Overlay::emit()` in the Core library via a typed `broadcast::channel<OverlayPayload>(64)`.
- **kiki-vr crate** (`crates/kiki-vr/`): Standalone workspace crate containing `VrOverlayHandle`, `VrOverlay`, `VrBridge`, and `VrSettings`. Windows-only VR code is `cfg(windows)`-gated.
- **VrOverlayHandle**: Send+Sync wrapper that spawns a dedicated thread for `VrOverlay` (which is `!Send` due to COM). Uses bounded `sync_channel(64)` with backpressure (drops on full). Implements `Drop` for graceful shutdown via channel disconnect + thread join.
- **VrBridge**: Translates `OverlayPayload` into `VrWidget` entries, manages zone-based layout (9-anchor grid), enforces FIFO eviction and global widget caps, renders to a 2048x2048 RGBA atlas via DirectWrite, and publishes to shared memory.
- **Shared memory**: Triple-buffered lock-free SPSC protocol at `Local\KikiVROverlay`. See [VR overlay SHM IPC](../ipc/vr-overlay-shmem.md).

See [VR Widget Zone Layout](../knowledge/vr-widget-zone-layout.md) for zone configuration and [kiki-vr-compositor](../../crates/kiki-vr-compositor/README.md) for atlas rendering internals.

## Authoritative Resources

- **Communication Protocol**: See [IPC Documentation](../ipc/core-agent.md) for WebSocket and JSON schema details.
- **Unified DCS Data Plane**: See [unified-dcs-data-plane.md](unified-dcs-data-plane.md) for Core-owned source reconciliation, state snapshotting, and SSE stream semantics.
- **VR Overlay Shared Memory**: See [VR overlay SHM IPC](../ipc/vr-overlay-shmem.md) for the atlas + layout shared memory protocol.
- **HTTP REST API**: Port 7201 provides `/health`, `/v1/state`, `/v1/command`, `/v1/stream` (SSE), `/v1/transcripts`, and `/v1/briefing` endpoints. See `crates/kiki-api/src/server.rs`.
- **Audio Streaming**: See [Launcher-Agent Audio](../ipc/launcher-agent-audio.md) for PTT-gated audio streaming with channel context.
- **Authoritative Contracts**: All message fields are defined in [contracts/](../../contracts/). Notable new contracts include [Unified State](../../contracts/unified-state.schema.json), [Stream Frame](../../contracts/stream-frame.schema.json), [Transcripts Response](../../contracts/transcripts-response.schema.json), and [Briefing Response](../../contracts/briefing-response.schema.json). **Do not restate schema fields here.**
- **VAICOM Adapter**: Module entry and local ownership docs are in [crates/kiki-dcs/src/vaicom/README.md](../../crates/kiki-dcs/src/vaicom/README.md).
- **Agent Service Boundary**: See [agent-service-boundary.md](agent-service-boundary.md) for the contract between Core and Agent Service (rio).
- **Core WebSocket Port**: The canonical port for Core is `7200`.
- **Audio WebSocket Port**: The Launcher streams audio to the Agent Service on port `8080`.

---

## Long-term Vision

- VR overlay via OpenXR layer (implemented in `openxr-layer/`)
- Additional aircraft support (F/A-18C, F-16C)
- Multi-player/wingman coordination
- AI personality customization


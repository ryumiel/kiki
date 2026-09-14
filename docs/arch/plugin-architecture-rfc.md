# Plugin Architecture RFC

> **Status:** Draft -- evaluated. This document captures the design exploration, agent
> review findings, and resolved design decisions from the April 2026 architectural
> evaluation. It will be refined through iteration before graduating to an accepted
> architecture doc and ADR(s).
>
> **Roadmap item:**
> [pluggable-platform-architecture.md](../roadmap/pluggable-platform-architecture.md)
>
> **Evaluation summary (2026-04-03):**
> - All 9 coupling points in kiki-core verified as accurate against the codebase.
> - Phase 0 prerequisite (api-worldmodel-coupling) was resolved on 2026-03-31 and has since
>   regressed; see §8.1 item 1 and §9.1.
> - RecipientClass (34 files across 6 crates) confirmed as the highest-leverage
>   coupling point.
> - All 8 open questions have been investigated and resolved with concrete
>   recommendations backed by precedent from established projects.
> - **Strategic recommendation:** a typed relay stepping stone before full plugin
>   abstraction — ship the concrete macOS/Windows split first, generalize when a
>   second plugin arrives.

## 1. Motivation

Kiki is currently a DCS World voice companion. The long-term vision is a **voice
companion platform** that can integrate with multiple applications simultaneously:
flight sims, racing sims, music players, debrief tools, and novel output modalities
like 3D avatar rendering.

The strongest concrete driver is **cross-platform split deployment**: DCS and VR
hardware live on Windows, but the speech engine, AI service, and desktop UI should be
able to run on macOS. A well-defined plugin boundary doubles as the network boundary
for split-machine deployment.

## 2. Core Idea

Separate **what Kiki knows how to do** (voice recognition, intent matching, AI
conversation, feedback rendering) from **what applications it talks to** (DCS cockpit,
Spotify, iRacing telemetry, TacView replay).

The platform owns the voice-to-action pipeline. Plugins contribute domain knowledge:
what state exists, what the user can say, what happens when they say it, and how
feedback is rendered.

```
                         Kiki Platform (kiki-core + kiki-runtime)
                    ┌──────────────────────────────────────────────┐
                    │  Audio Pipeline ─► Speech Engine ─► Intent   │
                    │                                     Router   │
                    │                                       │      │
                    │              Plugin Registry ◄────────┘      │
                    │          ┌───────┼───────┼────────┐          │
                    │          ▼       ▼       ▼        ▼          │
                    │       DCS     Music   Racing   Avatar        │
                    │      (App)   (App)    (App)   (Render)       │
                    └──────────────────────────────────────────────┘
```

## 3. Plugin Roles

> **Reading guide:** Sections 3-7 define the **long-term architectural target** -- the
> plugin trait system that Kiki evolves toward. They are not the next deliverable.
> Section 9 defines the recommended next step (typed relay, Phase 0.5). Read sections
> 3-7 as the north star that informs Phase 0.5 design decisions and provides the
> evolutionary target when a second plugin use case arrives.

### 3.1 AppPlugin -- application integration

An `AppPlugin` represents an external application that Kiki can interact with. Multiple
AppPlugins can be active simultaneously (e.g., DCS + music control).

**Responsibilities:**

| Concern | What the plugin provides |
|---------|------------------------|
| Context | Real-time state from the application (cockpit instruments, now playing, lap times) |
| Intents | What the user can say -- phrase lists, grammar fragments, recipient definitions |
| Validation | Whether an intent is currently allowed (radio not tuned, playback stopped) |
| Execution | What happens when an intent matches (send VAICOM command, call Spotify API) |

**Resolved design (single trait with defaults -- see [section 10.1](#101-single-trait-with-defaults)):**

```rust
#[async_trait]
trait AppPlugin: Send + Sync + 'static {
    // --- Identity (required) ---
    fn id(&self) -> &str;
    fn display_name(&self) -> &str;

    // --- Context (optional -- return None if plugin has no context) ---
    fn context_schema(&self) -> Option<serde_json::Value> { None }

    // --- Intents (optional -- return empty if plugin has no voice commands) ---
    fn intents(&self) -> Vec<IntentDefinition> { vec![] }
    fn recipients(&self) -> Vec<RecipientDefinition> { vec![] }

    // --- Validation (optional -- defaults to allow-all) ---
    fn validate(&self, _intent: &MatchedIntent, _ctx: &PluginContext)
        -> Result<(), BlockedReason> { Ok(()) }

    // --- Execution (optional -- returns NotImplemented for context-only plugins) ---
    async fn execute(&self, _intent: &MatchedIntent, _ctx: &PluginContext)
        -> Result<ExecutionResult, PluginError> {
        Err(PluginError::NotImplemented)
    }

    // --- Lifecycle (activate required; deactivate optional) ---
    fn on_activate(&mut self, handle: PluginHandle) -> Result<(), PluginError>;
    fn on_deactivate(&mut self) {}

    // --- Health (optional -- defaults to healthy) ---
    fn health(&self) -> PluginHealth { PluginHealth::Healthy }

    // --- Configuration (optional) ---
    fn default_config(&self) -> serde_json::Value { serde_json::Value::Null }
    fn apply_config(&mut self, _config: serde_json::Value)
        -> Result<(), PluginError> { Ok(()) }

    // --- Dependencies (optional -- informational for health UI, not enforced) ---
    fn wants_context(&self) -> &[&str] { &[] }
}
```

Context publishing is inverted: the platform grants a `PluginHandle` at activation that
contains a `broadcast::Sender<ContextUpdate>`. The plugin publishes through it. The
platform owns the channel and fans out to consumers. This matches the existing pattern
in `RuntimeWiring` where all `broadcast::Sender` handles are runtime-owned.

**Locking model:** `on_activate(&mut self)` and `on_deactivate(&mut self)` are
lifecycle methods called exactly once, under exclusive access. The `PluginRegistry`
holds plugins behind `RwLock<Box<dyn AppPlugin>>`, acquiring write locks only during
lifecycle transitions. All concurrent methods (`validate`, `execute`, `intents`,
`health`) take `&self` — plugins that need mutable state in these methods must use
interior mutability (`Mutex`, `RwLock`, or atomics), consistent with existing patterns
like `CoreRuntime`'s `Arc<RwLock<...>>` wrappers.

### 3.2 RenderPlugin -- output modality

A `RenderPlugin` presents feedback to the user. Multiple RenderPlugins can be active
simultaneously (e.g., VR overlay + 3D avatar).

```rust
#[async_trait]
trait RenderPlugin: Send + Sync + 'static {
    fn id(&self) -> &str;
    fn supported_channels(&self) -> Vec<RenderChannel>;
    async fn render(&self, event: &FeedbackEvent) -> Result<(), PluginError>;
    fn on_activate(&mut self, handle: RenderHandle) -> Result<(), PluginError>;
    fn on_deactivate(&mut self);
    fn health(&self) -> PluginHealth;
}
```

### 3.3 Roles summary

| Role | Provides | Consumes | Examples |
|------|----------|----------|----------|
| AppPlugin | Context, intents, execution | Matched intents, platform commands | DCS, music, racing, TacView |
| RenderPlugin | Visual/spatial rendering | FeedbackEvents | VR overlay, 3D avatar, desktop HUD |
| Platform (not a plugin) | Audio, speech, intent routing, Rio AI, API | Everything | kiki-core, kiki-runtime, kiki-speech |

## 4. Split-Machine Deployment

The plugin boundary is also the network boundary. Any plugin can run locally
(in-process) or remotely (on another machine), transparently.

### 4.1 Why: hardware affinity

Different hardware lives on different machines:

| Hardware | Machine | Why |
|----------|---------|-----|
| VR headset mic | Windows | VR runtime is Windows-only |
| HOTAS PTT button | Windows | Connected to the gaming PC |
| DCS World | Windows | Windows-only application |
| VR display (OpenXR) | Windows | VR runtime is Windows-only |
| Developer workstation | macOS | Development and daily use |

The deployment topology adapts to where hardware lives:

| Scenario | Windows runs | macOS runs |
|----------|-------------|-----------|
| DCS + VR | DcsPlugin, VrRenderPlugin, audio capture, PTT | Platform brain, Rio, desktop UI |
| DCS flat screen | DcsPlugin | Platform brain, Rio, audio, PTT, UI |
| Music only | (nothing) | Everything local |
| Racing + music | RacingPlugin, audio, PTT | Platform brain, Rio, MusicPlugin, UI |

### 4.2 Remote plugin transport

A `RemoteAppPlugin` proxy implements `AppPlugin` locally but forwards all calls over
WebSocket to a `PluginHost` process on the remote machine. The remote `PluginHost`
runs the real plugin implementation.

```
    macOS (platform)                         Windows (plugin host)
┌────────────────────────┐              ┌─────────────────────────┐
│  PluginRegistry        │              │  PluginHost             │
│    ├─ MusicPlugin      │              │    ├─ DcsPlugin (real)  │
│    │   (local, real)   │              │    └─ VrRenderPlugin    │
│    ├─ RemoteAppPlugin ◄┼──── WS ─────┼─►  (real)              │
│    │   id: "dcs"       │              │                         │
│    └─ RemoteRender    ◄┼──── WS ─────┼─►                       │
│        id: "vr"        │              │                         │
└────────────────────────┘              └─────────────────────────┘
```

The plugin itself does not know whether it is local or remote. The platform swaps in
the proxy at configuration time.

### 4.3 Wire protocol

All plugin communication is naturally serializable. Following the precedent of
[ADR-013](../adr/adr-013-dedicated-audio-websocket.md), the plugin transport uses
**two WebSocket connections per plugin host** -- a control connection (JSON) and an
audio connection (binary) -- to avoid head-of-line blocking between variable-latency
control messages and continuous audio frames.

**Control connection (JSON) -- Plugin Host --> Platform:**

| Message | Content | Frequency |
|---------|---------|-----------|
| `hello` | Plugin ID, intent catalog, context schema, system prompt fragment, health | Once at connect |
| `context_update` | Serialized context delta (with `seq` number) | ~4 Hz (coalesced) |
| `execute_result` | Request ID, execution result or error | Per command |
| `health` | Plugin health status | Heartbeat |
| `ptt_event` | Press/release with context (includes `plugin_scope`) | Sporadic |
| `error` | Protocol-level or plugin-internal error | Sporadic |
| `transcript` | Recognized speech text for display | Per recognition |

**Control connection (JSON) -- Platform --> Plugin Host:**

| Message | Content | Frequency |
|---------|---------|-----------|
| `welcome` | Auth token, platform capabilities | Once at connect |
| `execute` | Request ID, intent ID, payload | Per voice command |
| `feedback` | FeedbackEvent for render plugins | Per overlay update |
| `deactivate` | Shutdown signal | Once |

**Audio connection (binary) -- bidirectional:**

| Message | Direction | Content | Frequency |
|---------|-----------|---------|-----------|
| `audio_frame` | PluginHost --> Platform | PCM from remote mic | Continuous during PTT (~48 KB/s at 24kHz PCM16) |
| `audio_playback` | Platform --> PluginHost | PCM for TTS/SFX | Sporadic |

The north-star control connection uses JSON over WebSocket, similar to the existing
[Core-Rio WebSocket protocol](../ipc/core-rio.md). Phase 0.5 refines this to binary
WebSocket frames with a `msg_type` prefix (see section 9.1.1); the generic protocol
may adopt the same binary framing or evolve differently based on Phase 0.5 learnings.
The message types are largely novel: `context_update` coalescing at 4 Hz, `hello`
registration with intent catalogs, and `ptt_event` with plugin scoping have no
Core-Rio equivalents. The audio
connection follows the existing
[Core-Rio dedicated audio connection](../ipc/core-rio.md#audio-streaming-dedicated-connection)
pattern directly, using ADR-013 framing with the concrete audio port supplied by the
platform handshake rather than fixed. The Phase 0.5 typed relay (section 9.1.1)
defines the concrete DCS-specific wire types; generalization to plugin-generic schemas
is deferred to Phase 2.

**Reconnection:** On disconnect, the plugin host reconnects and re-sends `hello` with
full state (complete intent catalog + full context snapshot). The platform treats this
as a fresh registration. In-flight `execute` requests at the time of disconnect are
considered failed. This "stateless reconnect" model avoids the complexity of
delta-replay.

### 4.4 Audio topology

When audio hardware is remote (VR headset on Windows), the audio path becomes:

```
VR Mic (Windows) ──PCM over WS──► Vosk (macOS) ──► Intent Match
                                                        │
Rio TTS (macOS) ──PCM over WS──► VR Speakers (Windows) ◄┘ execute
```

Latency budget:
- Network RTT: ~1-2ms on a wired home LAN, ~5-10ms on WiFi
- End-to-end audio path (VR mic → Vosk input): ~30-80ms total, comprising network
  RTT, audio capture buffer latency (~10-20ms at 24kHz), WebSocket framing, and
  JSON/binary serialization. The range depends on OS scheduling and WiFi jitter.
- Audio bandwidth: ~48 KB/s per direction (24kHz PCM16 mono); ~96 KB/s bidirectional
  peak during simultaneous capture + playback
- Recognition happens locally on macOS after receiving the stream
- The user already waits for voice recognition (~200-500ms); the ~30-80ms network
  path adds acceptable latency within this tolerance
- TTS playback streams back similarly

When audio hardware is local (macOS mic for music-only mode), no network hop exists.
The audio pipeline configuration determines the source/sink at startup.

## 5. What Moves Out of kiki-core

For `kiki-core` to become the generic platform kernel, the following must be extracted:

| Current location | What | Destination |
|-----------------|------|-------------|
| `kiki-core::aircraft` | F-14 definition, `AircraftDefinition` loader | `kiki-dcs` (implements `AppPlugin::recipients` and context) |
| `kiki-core::comms` | Communication intent logic | `kiki-dcs` (intent validation and routing) |
| `kiki-core::routing` | `RecipientClass` closed enum, `RoutingCategory` with `vaicom_reccat()` | Core keeps a generic `RecipientId(String)` type; DCS-specific routing moves to `kiki-dcs` |
| `kiki-core::context_v2` | `ContextSnapshotV2` (cockpit-shaped) | `kiki-dcs` as a DCS-specific context type; core keeps a generic `ContextSnapshot` trait |
| `kiki-core::intents::catalog` | `IntentEntry` with `vaicom_message_id`, `vaicom_slug`, `direct_command` | Split: recognition fields stay in core `IntentDefinition`; execution metadata moves to `kiki-dcs` |
| `kiki-core::contracts` | Generated `COMMS_INTENTS` arrays | Generated per-plugin; DCS intents generated in `kiki-dcs` |
| `kiki-core::world_model_types` | `SOURCE_DCS_BIOS` etc. constants | `kiki-dcs`; core uses `source: String` |
| `kiki-core::frequency` | Radio frequency handling | `kiki-dcs` |
| `kiki-core::mission` | DCS mission context | `kiki-dcs` |
| `kiki-api::world_model` | `WorldModel` with `update_from_telemetry`, direct `kiki-dcs` imports | Generic `WorldModel` accepts `ContextUpdate` from any plugin; DCS-specific reconciliation moves to `kiki-dcs` |
| `kiki-runtime::tool_bridge` | Hardcoded `COMMS.`/`JESTER.`/`SYS.`/`CHK.` prefix dispatch | Plugin-delegated: each plugin validates and executes its own namespace |
| `kiki-runtime::runtime` | `CoreRuntime` creates `IngestCoordinator`, `VaicomClient` directly | Plugin registry: `DcsPlugin` brings its own IO tasks |

**What stays in kiki-core (generic platform):**

- Overlay / feedback event types and broadcast
- Transcript buffer
- Session logging
- IPC token generation
- Path resolution
- Logging infrastructure
- Generic intent matching pipeline (phrase lookup, cooldowns)
- Generic rule engine (data-driven, accepting plugin-contributed rules)
- Checklist runner (generic data structure; checklist content comes from plugins)
- Plugin trait definitions and `PluginRegistry`
- Generic `RecipientId`, `IntentDefinition`, `FeedbackEvent` types

## 6. Impact on Speech Pipeline

The speech pipeline is the subsystem most affected by multi-plugin intents.

### 6.1 Current model

1. PTT pressed with `RadioContext` (radio, frequency, recipient)
2. `RecipientClass` resolved from radio context (closed 8-variant enum)
3. Grammar loaded for that `RecipientClass` (pre-built at startup)
4. Vosk recognizes against scoped grammar
5. Phrase looked up in `IntentCatalog` for that class
6. Intent dispatched to `ToolBridge`

### 6.2 Adapted model

1. PTT pressed with session context (which plugins are active, what input mode)
2. **Plugin-scoped grammar**: active AppPlugins contribute their intents; the grammar
   manager builds a session grammar from the union of active plugins' phrases, scoped
   by the current session context
3. Vosk recognizes against the composed grammar
4. Phrase looked up across all active plugins' intent registrations
5. If ambiguous (same phrase in multiple plugins), disambiguation strategy applies:
   - **Context-first**: if PTT came from a radio, route to the sim plugin
   - **Prefix-based**: structured commands with recipient tokens disambiguate naturally
   - **Rio fallback**: ambiguous free-form speech routes to Rio for AI disambiguation
6. Matched intent dispatched to the owning plugin's `execute()`

### 6.3 Grammar composition strategy

**Do not mix unscoped phrases from different plugins in the same grammar.** This
degrades Vosk recognition accuracy and creates ambiguity.

Preferred approach: **session-scoped plugin selection**. The active session context
determines which plugin's grammar is loaded:

- Radio PTT on a DCS frequency --> DCS plugin grammar only
- Dedicated music hotkey --> music plugin grammar only
- General "assistant" activation --> universal grammar (Rio handles disambiguation)
- No explicit scope --> use the "primary" active plugin's grammar

This preserves the current `RecipientClass`-based grammar partitioning but makes it
plugin-driven rather than hardcoded.

## 7. Example Plugins

### 7.1 DCS World (AppPlugin) -- migration of existing code

```rust
struct DcsPlugin {
    ingest: IngestCoordinator,     // DCS-BIOS + VAICOM + Lua
    vaicom: VaicomClient,          // command execution
    intents: Vec<IntentDefinition>, // loaded from contracts/intents/
    execution_map: HashMap<String, DcsExecution>, // VAICOM IDs, device commands
    ctx_tx: Option<broadcast::Sender<ContextUpdate>>,
}

impl AppPlugin for DcsPlugin {
    fn id(&self) -> &str { "dcs" }
    fn intents(&self) -> Vec<IntentDefinition> { self.intents.clone() }
    fn recipients(&self) -> Vec<RecipientDefinition> {
        vec![atc(), carrier(), awacs(), tanker(), flight(), ground_crew(), jester(), jtac()]
    }
    async fn execute(&self, intent: &MatchedIntent, ctx: &PluginContext)
        -> Result<ExecutionResult, PluginError> {
        let exec = self.execution_map.get(&intent.id).ok_or(/* ... */)?;
        self.vaicom.send_command(exec).await?;
        Ok(ExecutionResult::ok())
    }
    // ...
}
```

### 7.2 Music Player (AppPlugin) -- first non-DCS plugin

```rust
struct MusicPlugin {
    client: SpotifyClient,  // or system media API
}

impl AppPlugin for MusicPlugin {
    fn id(&self) -> &str { "music" }
    fn intents(&self) -> Vec<IntentDefinition> {
        vec![
            IntentDefinition::new("music::PLAY", &["play", "play music", "resume"]),
            IntentDefinition::new("music::PAUSE", &["pause", "stop music"]),
            IntentDefinition::new("music::NEXT", &["next", "skip", "next song"]),
            IntentDefinition::new("music::VOLUME_UP", &["louder", "volume up"]),
            // ...
        ]
    }
    async fn execute(&self, intent: &MatchedIntent, _ctx: &PluginContext)
        -> Result<ExecutionResult, PluginError> {
        match intent.id.as_str() {
            "music::PLAY" => self.client.play().await?,
            "music::PAUSE" => self.client.pause().await?,
            // ...
        }
        Ok(ExecutionResult::ok())
    }
}
```

### 7.3 VR Overlay (RenderPlugin) -- extraction of existing code

```rust
struct VrOverlayPlugin {
    handle: VrOverlayHandle,  // existing kiki-vr code
}

impl RenderPlugin for VrOverlayPlugin {
    fn id(&self) -> &str { "vr-overlay" }
    fn supported_channels(&self) -> Vec<RenderChannel> {
        vec![RenderChannel::Text, RenderChannel::Card, RenderChannel::Subtitle,
             RenderChannel::Checklist]
    }
    async fn render(&self, event: &FeedbackEvent) -> Result<(), PluginError> {
        let payload = event.to_overlay_payload()?;
        self.handle.send(payload);
        Ok(())
    }
}
```

### 7.4 3D Avatar (RenderPlugin) -- new output modality

```rust
struct AvatarPlugin {
    renderer: AvatarRenderer,
}

impl RenderPlugin for AvatarPlugin {
    fn id(&self) -> &str { "avatar" }
    fn supported_channels(&self) -> Vec<RenderChannel> {
        vec![RenderChannel::Animation, RenderChannel::LipSync,
             RenderChannel::Emotion]
    }
    async fn render(&self, event: &FeedbackEvent) -> Result<(), PluginError> {
        match event {
            FeedbackEvent::Subtitle { text, .. } => {
                self.renderer.set_lip_sync(text).await?;
            }
            FeedbackEvent::Animation { trigger, .. } => {
                self.renderer.play_animation(trigger).await?;
            }
            _ => {} // ignore unsupported channels
        }
        Ok(())
    }
}
```

## 8. Design Constraints

These constraints emerged from architectural analysis and inform the design decisions
throughout this RFC.

### 8.1 Coupling points to break

The following coupling surfaces must be addressed, roughly in order of difficulty:

1. **`kiki-api`** depends on `kiki-dcs` in production. The `WorldModel` imports were
   removed on 2026-03-31 through three refactors: `update_from_lua()` accepts
   `kiki_core::context_v2::LuaSnapshot`, `update_from_vaicom()` accepts
   `kiki_core::comms::VaicomSnapshot`, and DCS-BIOS parsing uses the
   `kiki_core::comms::BiosMemorySource` trait. The dependency has since returned:
   `crates/kiki-api/Cargo.toml` lists `kiki-dcs` under `[dependencies]` because
   `stream.rs` and `subscriptions.rs` import `kiki_dcs::dcs_bios::{ControlDef, OutputDef}`
   for delta subscriptions. The planned fix is a control-catalog trait owned by
   `kiki-core`; until it lands, this gate is open.
2. **`RecipientClass`** is a closed 8-variant enum used as HashMap keys, grammar
   partition keys, session mode selectors, and API serialization boundaries across 6
   crates.
3. **`ToolBridge`** has hardcoded `if intent.starts_with("COMMS.")` namespace routing
   with per-namespace validation logic (radio checks, ICS checks, weight-on-wheels).
4. **`IntentCatalog`** is immutable-after-load (`Arc`-shared). Plugin registration
   requires mutable catalog operations after construction. Solution: `CatalogBuilder`
   that produces an immutable `Arc<IntentCatalog>` after all plugins have registered,
   before speech pipeline starts.
5. **`include_str!` + `LazyLock`** for F-14 definitions embeds DCS data at compile
   time. Plugins need runtime loading.

### 8.2 Rust API design decisions

- **Async in `dyn` traits**: use `async-trait` crate (existing precedent in
  [`RecognizerBackend`](../../crates/kiki-speech/architecture.md)). RPITIT is not
  object-safe for heterogeneous `Vec<Box<dyn AppPlugin>>`.
- **Context ownership**: inverted -- platform owns `broadcast::Sender`, grants plugin a
  `PluginHandle`. This matches existing
  [`RuntimeWiring`](../../crates/kiki-runtime/README.md) patterns.
- **Context typing**: hybrid -- typed within each plugin, `serde_json::Value` at the
  bus boundary. Rio is TypeScript consuming JSON; type erasure is forced by
  architecture.
- **Grammar conflicts**: session-scoped plugin selection, not phrase mixing. Do not let
  multiple plugins inject unscoped phrases into the same Vosk grammar.
- **Error isolation**: For local (in-process) plugins, `catch_unwind` catches panics
  and per-plugin `tokio::time::timeout` guards against hung async operations, but true
  isolation is limited — infinite loops, unbounded allocation, and blocking the async
  executor require careful code review. For remote plugins, process isolation provides
  real protection. A panicking or hung local plugin must not crash the platform.

### 8.3 Rio integration requirements

For Rio to work with plugin-contributed capabilities:

- **`CallabilityEntry`** must gain a `plugin_id` field so Rio knows which plugin owns
  each capability. Plugin activation/deactivation is signaled through existing
  `capability_delta` messages (no new SSE event types needed).
- **`PttChannelContext`** must gain an optional `plugin_scope` field for per-utterance
  plugin scoping (e.g., radio PTT scopes to DCS, assistant hotkey scopes to all).
- **`Intent` type** in Rio's TypeScript contracts must loosen from a closed union to
  `string` so plugins can contribute new intent IDs.
- **Each plugin contributes a `system_prompt_fragment`** describing its domain and
  capabilities. Rio concatenates these to compose AI session instructions.
- **Disambiguation**: if Core cannot resolve which plugin an intent belongs to, it
  routes to Rio's smart lane. The AI model disambiguates using function calling -- no
  new disambiguation protocol needed.

### 8.4 Security model

The plugin transport is designed for a **trusted home LAN** between machines owned by
the same person. The threat model is defense-in-depth, not internet-facing security.

- **Local plugins** are compiled into the platform binary and share its process. They
  are fully trusted. The plugin trait boundary is an abstraction boundary, not a
  security boundary.
- **Remote plugins** authenticate using the existing startup-generated auth token
  ([ADR-011](../adr/adr-011-ipc-auth-token.md)), extended to the plugin transport.
  The token is distributed via file or environment variable, consistent with Core-Rio
  IPC.
- **Backpressure**: all plugin communication uses bounded channels with
  drop-or-coalesce semantics to prevent memory exhaustion from buggy plugins. This
  follows existing patterns (VR overlay `sync_channel(64)`, audio mixer ring buffers,
  SSE ring buffer).
- **PluginHost-side validation**: the PluginHost independently validates that incoming
  `execute` messages reference intent IDs it actually registered, rejecting unknown
  intents.
- **Token distribution UX**: when deploying across machines, the user must copy the
  auth token from the platform to the PluginHost configuration. The mechanism (UI
  display, QR code, shared environment variable) is a UX design decision for Phase 2.
- **TLS**: not required for trusted home LANs. The architecture uses standard WebSocket
  (`ws://`) which trivially upgrades to `wss://` if the deployment moves to untrusted
  networks. TLS is deferred, not precluded.

### 8.5 Pragmatic concerns

- **Premature generalization risk**: the project has one application (DCS), one aircraft
  (F-14), and zero non-DCS integrations. The mitigating factor is that cross-platform
  deployment is a concrete, immediate use case that justifies the plugin boundary as a
  network boundary.
- **Alternative for non-sim domains**: simple integrations (music, TacView) may not
  need full `AppPlugin` implementations. Rio tool calls through the existing AI lane
  can handle "play jazz" or "show the merge" without core changes. Graduate to
  `AppPlugin` only when real-time state ingestion is needed.
- **Hard prerequisite**: resolve api-worldmodel-coupling tech debt before beginning
  Phase 1. The gate was met on 2026-03-31 and has since regressed (§8.1 item 1); it is
  open again.

### 8.6 Strategic assessment: typed relay stepping stone

The April 2026 evaluation surfaced a strategic question: should the project commit to
the full plugin system, or ship a narrower "typed relay" for the primary use case
(macOS/Windows split) first?

**Precedent analysis** (Docker, Synergy/Barrier, Moonlight/Sunshine, PulseAudio,
YAGNI/Rule of Three) strongly favors narrow-first for a solo developer project with
one concrete use case:

- Docker started as a thin LXC wrapper and discovered the right abstractions by
  shipping narrow first.
- Synergy's narrow keyboard/mouse relay shipped in 2001 and remained sufficient for
  20+ years.
- Moonlight/Sunshine never needed a plugin architecture -- the relay pattern was
  sufficient because the problem domain is inherently narrow.

**Recommendation:** build a **typed relay** (`kiki-relay`) as a stepping stone that
naturally evolves into the plugin system when a second plugin arrives. See
[section 9](#9-delivery-strategy) for the concrete phasing. The full plugin trait
system (sections 3-7) remains the architectural north star but is not committed to
delivery until a second concrete use case validates the trait boundaries.

## 9. Delivery Strategy

Delivery sequencing details and exit criteria live in the
[roadmap item](../roadmap/pluggable-platform-architecture.md). This section captures
the high-level phase ordering rationale and the typed relay stepping stone strategy.

### 9.1 Phased delivery

**Phase 0 (hard gate): OPEN.** The api-worldmodel-coupling work landed on 2026-03-31
(`WorldModel` consumes `kiki-core` snapshot types and the `BiosMemorySource` trait, and
`kiki-dcs` dropped to a dev-dependency), but `kiki-api` has since re-acquired a production
`kiki-dcs` dependency for stream delta subscriptions. The gate stays open until a
`kiki-core`-owned control-catalog trait replaces that import.

**Phase 0.5 (typed relay -- after foundation work):** Ship the macOS/Windows split
without the full plugin system. Foundation work (data pipeline tech debt, gauge DX,
domain-scoped event model) is sequenced first; see the
[roadmap README](../roadmap/README.md#delivery-sequencing) for milestone ordering.

1. Define `RelayToCore` and `CoreToRelay` wire types in a new `kiki-transport`
   crate (see section 9.1.1 for the concrete design).
2. Build `kiki-relay` -- a Windows binary that reuses `kiki-dcs` (DCS-BIOS ingest,
   VAICOM listeners) and `kiki-runtime` audio capture as library dependencies. The
   relay is glue code (~800-1200 lines of new code) that wires existing ingest and
   audio capture into the WebSocket transport. It does not reimplement parsing or
   audio pipeline logic.
3. Add `RemoteDcsSource` in `kiki-runtime` that connects to the relay's WebSocket and
   feeds received messages into the same typed channels that local `udp_task`,
   `vaicom_task`, and `lua_task` currently produce. The integration point is the
   existing channel types: `mpsc::Sender<kiki_dcs::vaicom::VaicomState>`,
   `mpsc::Sender<kiki_dcs::vaicom::protocol::RadioEvent>`,
   `mpsc::Sender<MissionLifecycleEvent>`, and
   the `WorldModel::update_from_*` methods that accept `kiki-core` abstract types.
   The runtime selects local or remote source at startup based on configuration.
4. No plugin traits, no PluginRegistry, no RemoteAppPlugin proxies.

**Rationale:** the `RelayToCore`/`CoreToRelay` enums become one concrete wire protocol to
generalize from when a second plugin arrives. The relay binary becomes the
`PluginHost`. The `RemoteDcsSource` becomes one `RemotePluginSource` implementation.
You refactor *with* concrete examples rather than *without* them.

#### 9.1.1 kiki-transport crate design

**Wire message types:**

```rust
/// Control connection messages (relay → platform)
enum RelayToCore {
    Hello { relay_version: u32, protocol_version: u32, auth_token: String, hostname: String },
    DcsBiosFrame { seq: u64, data: Vec<u8> },           // raw DCS-BIOS packet
    VaicomState(VaicomSnapshot),                          // coalesced VAICOM state
    VaicomRadioEvent(RadioEvent),                         // individual radio events
    MissionLifecycle(MissionLifecycleEvent),              // mission start/stop/change
    PttEvent { pressed: bool, tx_slot: u8, timestamp_ms: u64 },
    Health { sources: HashMap<String, SourceStatus> },    // periodic heartbeat
    Error { code: String, message: String },              // relay-side error report
}

/// Control connection messages (platform → relay)
enum CoreToRelay {
    Welcome { protocol_version: u32, auth_ok: bool, audio_ws_port: Option<u16> },
    DcsCommand(DcsCommand),                               // command execution
    Deactivate,                                           // graceful shutdown
}

/// Audio connection (binary, bidirectional)
// Reuses the existing Core-Rio binary audio framing (6-byte header:
// 1 byte msg_type, 4 bytes sample_rate LE u32, 1 byte flags, then PCM16 payload).
// See crates/kiki-dcs/src/transport/binary_audio.rs for the canonical format.
// relay → platform: framed PCM16 24kHz mono audio (VR mic capture)
// platform → relay: framed PCM16 24kHz mono audio (TTS playback)
```

**Relationship to section 4.3 generic protocol:** Section 4.3 defines the north-star
plugin protocol. Section 9.1.1 defines the Phase 0.5 concrete wire types. **For
Phase 0.5, section 9.1.1 is the canonical source.** The mapping:

| Section 4.3 (generic, future) | Section 9.1.1 (Phase 0.5) | Notes |
|------|------|-------|
| `hello` | `Hello` | Same handshake role; Phase 0.5 carries only connection metadata — intent catalog and context schema are implicit (hardcoded DCS) |
| `context_update` | `DcsBiosFrame`, `VaicomState`, `VaicomRadioEvent`, `MissionLifecycle` | DCS-specific; generalized in Phase 2 |
| `execute_result` | (not needed) | Relay does not report execution results; commands are fire-and-forget via VAICOM |
| `health` | `Health` | Same role |
| `ptt_event` | `PttEvent` | Same role |
| `error` | `Error` | Same role |
| `transcript` | (not needed) | Speech recognition runs on platform, not relay |
| `welcome` | `Welcome` | Same role |
| `execute` | `DcsCommand` | DCS-specific; generalized in Phase 2 |
| `feedback` | (not needed) | VR overlay renders locally on Windows from shared memory, not via relay |
| `deactivate` | `Deactivate` | Same role |

**Serialization and framing:**

- **Control connection:** All messages use **binary WebSocket frames** with a
  uniform 1-byte message type prefix followed by the payload:

  ```
  [ msg_type: u8 ] [ payload: remaining bytes ]
  ```

  For most message types the payload is JSON (UTF-8 encoded). For `DcsBiosFrame`
  the payload is `8-byte seq (LE u64) + raw DCS-BIOS bytes` (no JSON, no base64).
  This avoids the serde `Vec<u8>` serialization pitfall (default = JSON array of
  integers) and eliminates the need for special-case framing: every message on the
  control connection uses the same binary-prefix envelope.

  | `msg_type` | Direction | Payload format |
  |---|---|---|
  | `0x01` | relay→platform | `Hello` — JSON |
  | `0x02` | relay→platform | `DcsBiosFrame` — 8-byte seq LE u64 + raw bytes |
  | `0x03` | relay→platform | `VaicomState` — JSON |
  | `0x04` | relay→platform | `VaicomRadioEvent` — JSON |
  | `0x05` | relay→platform | `MissionLifecycle` — JSON |
  | `0x06` | relay→platform | `PttEvent` — JSON |
  | `0x07` | relay→platform | `Health` — JSON |
  | `0x08` | relay→platform | `Error` — JSON |
  | `0x81` | platform→relay | `Welcome` — JSON |
  | `0x82` | platform→relay | `DcsCommand` — JSON |
  | `0x83` | platform→relay | `Deactivate` — empty payload |

  Unknown `msg_type` values are logged and dropped (forward compatible per
  section 10.6). The `0x01`–`0x7F` range is reserved for relay→platform; `0x80`–
  `0xFF` for platform→relay.

  **Debuggability:** JSON payloads remain human-readable when the binary frame is
  decoded (e.g., `wscat --binary`, Wireshark WebSocket dissector). The 1-byte prefix
  adds negligible overhead compared to JSON text frames with a `"type"` string field.

- **Audio connection:** Reuses the existing Core-Rio binary audio framing: 6-byte
  header (`msg_type`, `sample_rate` LE u32, `flags`) followed by PCM16 payload. See
  `crates/kiki-dcs/src/transport/binary_audio.rs` for the canonical format. This
  follows ADR-013's dedicated audio WebSocket pattern.

**Wire format examples:**

```
// relay → platform: Hello (msg_type 0x01 + JSON payload)
[0x01] {"relay_version": 1, "protocol_version": 1, "auth_token": "kiki_abc123", "hostname": "GAMING-PC"}

// relay → platform: DcsBiosFrame (msg_type 0x02 + seq + raw bytes)
[0x02] [seq: 8 bytes LE u64] [raw DCS-BIOS packet bytes...]

// relay → platform: VaicomState (msg_type 0x03 + JSON payload)
[0x03] {"recipients": [...], "radios": [...], "player": {...}}

// relay → platform: PttEvent (msg_type 0x06 + JSON payload)
[0x06] {"pressed": true, "tx_slot": 1, "timestamp_ms": 1775260800000}

// relay → platform: Health (msg_type 0x07 + JSON payload)
[0x07] {"sources": {"dcs_bios": {"connected": true}, "vaicom_state": {"connected": true}}}

// relay → platform: Error (msg_type 0x08 + JSON payload)
[0x08] {"code": "EXEC_FAILED", "message": "VAICOM client not connected"}

// platform → relay: Welcome (msg_type 0x81 + JSON payload)
[0x81] {"protocol_version": 1, "auth_ok": true, "audio_ws_port": 7221}  // port is dynamic, not a fixed default

// platform → relay: DcsCommand (msg_type 0x82 + JSON payload)
[0x82] {"command_type": "comm_send", "intent": "COMMS.ATC_REQUEST_TAKEOFF", "payload": {...}}

// platform → relay: Deactivate (msg_type 0x83 + empty)
[0x83]
```

**Connection direction and lifecycle:**

- The **relay connects to the platform** (relay is the WebSocket client, platform is
  the server). This matches the existing pattern where Rio connects to Core on port
  7200. The platform listens on a dedicated relay control WebSocket port configured
  via `relay_control_ws_port` (default `7220`, chosen to avoid Rio's existing
  `:7210` default).
- **Connection URL:** `ws://{platform_host}:{port}/relay` for the control
  connection. Audio connection:
  `ws://{platform_host}:{audio_port}/relay/audio?token={auth_token}` where
  `audio_port` is provided in the `Welcome` message's `audio_ws_port` field. Because
  the audio URL carries credentials in the query string, implementations **must not**
  log, trace, or surface that URL verbatim in errors; redact query params first
  (e.g., with `kiki_core::ipc_token::redact_url_query`).
- At connect, the relay sends `Hello` with `protocol_version: 1` and includes
  `auth_token` in the `Hello` payload. The platform validates the protocol version
  and auth token from the JSON handshake (matching ADR-011's pattern for WebSocket
  control endpoints — query-param `?token=` is reserved for the audio connection
  only), then responds with `Welcome`. If version mismatch: platform closes with
  WebSocket close code 4001 and reason string. If auth fails: close code 4003. The
  relay does **not** retry auth failures (token is static; retrying would loop
  forever). Protocol version mismatch is also non-retriable.
- The relay opens the audio connection after receiving `Welcome`, using the
  `audio_ws_port` from `Welcome`, following ADR-013's dynamic port discovery pattern.
- **Duplicate connections:** If a relay sends `Hello` on a connection that already
  has an active session, the platform closes the old connection and treats the new
  `Hello` as a fresh registration.

#### 9.1.2 Error handling and resilience

**Relay-side error handling:**

| Failure | Relay behavior |
|---------|---------------|
| DCS-BIOS multicast stops (DCS exits) | `Health` message reports `dcs_bios: disconnected`. Relay stays running, reconnects when DCS restarts. |
| VAICOM listener disconnects | `Health` message reports `vaicom_state: disconnected`. Relay continues forwarding DCS-BIOS. |
| `DcsCommand` execution fails | `Error { code: "EXEC_FAILED", message }` sent on control connection. Platform surfaces as overlay feedback. |
| Audio capture device lost | `Health` message reports `audio: disconnected`. Platform falls back to local mic if available. |

**Platform-side error handling:**

| Failure | Platform behavior |
|---------|-----------------|
| Relay WebSocket disconnects | `RemoteDcsSource` marks all remote sources as disconnected. Stale threshold (existing `SOURCE_STALE_AFTER_SECS`) triggers health warnings. Reconnect loop with exponential backoff (1s, 2s, 4s, max 30s). |
| Relay sends unknown message type | Log at `warn`, drop message. Forward-compatible per section 10.6. |
| `DcsBiosFrame` arrives faster than processing | Bounded channel (`mpsc::channel(64)`) with `try_send` (drop-newest on full). VAICOM state updates coalesce (last-writer-wins). Matches existing `RuntimeWiring` backpressure patterns. |
| Audio frames arrive during no active session | Audio frames are dropped. The audio connection is always-on but the speech actor only consumes during PTT sessions. |

**Backpressure per message type:**

| Message type | Channel | Backpressure strategy |
|---|---|---|
| `DcsBiosFrame` | `mpsc::channel(64)` | `try_send`; drop newest on full (stale telemetry is useless — skipping the latest sample under burst is acceptable) |
| `VaicomState` | `tokio::sync::watch` | Last-writer-wins (state is a complete snapshot, not a delta; `watch` is the idiomatic Tokio primitive for this pattern) |
| `VaicomRadioEvent` | `mpsc::channel(32)` | Blocking `send`; events are discrete and should not be dropped |
| `MissionLifecycle` | `mpsc::channel(8)` | Blocking `send`; rare events that must not be lost |
| `PttEvent` | `mpsc::channel(8)` | Blocking `send`; PTT press/release must not be lost |
| `DcsCommand` (outbound) | `mpsc::channel(16)` | Blocking `send`; commands are safety-sensitive and must not be dropped implicitly |

**Malformed messages:** If a control frame has an unknown `msg_type`, or a JSON-typed
message contains invalid JSON, the platform logs at `warn` with the `msg_type` byte
and structural/parse error details and drops the message. It **must not** log the raw
frame payload directly — if a payload excerpt is needed for diagnostics, sensitive
fields (at minimum `auth_token`) must be redacted before logging. The connection is
**not** closed — a single malformed frame should not kill a session.

**Reconnection protocol:** On disconnect, the relay reconnects (exponential backoff:
1s, 2s, 4s, max 30s) and re-sends `Hello` with full current state (latest
`VaicomState` snapshot, current `Health` with accumulated source statuses). The
platform treats this as a fresh connection — any prior state for this relay is
discarded. In-flight `DcsCommand` messages at the time of disconnect are considered
failed. This "stateless reconnect" model matches the design in section 4.3 and avoids
delta-replay complexity.

**Rapid reconnection:** If the relay reconnects faster than the backoff schedule
(e.g., network flapping), the platform accepts each new connection and discards the
prior one. There is no rate limiting on reconnection — the relay's exponential backoff
is the throttle. The platform never holds more than one active connection per relay
hostname.

#### 9.1.3 What Phase 0.5 adds to contracts

Phase 0.5 introduces the `kiki-transport` crate with wire types. These are internal
Rust types, not published JSON schemas. Both control and audio connections use binary
WebSocket frames (control: 1-byte `msg_type` prefix + JSON or raw payload per
section 9.1.1; audio: 6-byte header per ADR-013 framing). The wire format is
self-documenting via the Rust enum definitions and the `msg_type` table. Formal JSON
Schema contracts in `contracts/` are deferred to Phase 1 when the protocol stabilizes
and needs cross-language documentation for Rio integration.

**Phase 1 (plugin traits -- when a second use case arrives):** Define `AppPlugin`,
`RenderPlugin`, `PluginRegistry` traits. Wrap DCS as the first `AppPlugin` using the
relay wire protocol as the concrete reference. Runtime assembles through plugin
registry. Behavioral parity with existing DCS integration.

**Phase 2 (generalized remote transport):** Generalize the relay's WebSocket protocol
into the plugin wire protocol (section 4.3). `RemoteAppPlugin`/`RemoteRenderPlugin`
proxies replace `RemoteDcsSource`. Multiple plugin hosts on different machines.

**Phase 3:** First non-DCS plugin (if a concrete use case emerges). Validates that
the traits generalize beyond flight sim.

**Phase 4:** Additional plugins and renderers as independent efforts.

### 9.2 What triggers the Phase 0.5 → Phase 1 transition

Phase 1 is triggered by a **concrete second plugin use case** -- not a hypothetical
one. Indicators:

- A non-DCS application actually needs real-time state ingestion (not just Rio tool
  calls)
- The `kiki-relay` protocol shows concrete friction from being DCS-specific
- A second aircraft requires fundamentally different intent/context schemas (beyond
  what the existing multi-aircraft data architecture can handle)

Until then, the typed relay provides the macOS/Windows split and the plugin trait
definitions (sections 3-7) serve as the architectural north star for future work.

### 9.3 RecipientClass migration sequence

`RecipientClass` (34 files across 6 crates) is the highest-leverage coupling point.
When Phase 1 arrives, it is migrated to `RecipientId(SmolStr)` in 5 incremental PRs.
See [section 12](#12-recipientclass-migration-strategy) for the full strategy.

## 10. Resolved Design Decisions

These were open questions that have been resolved through the April 2026 architectural
evaluation, backed by precedent analysis from established projects.

### 10.1 Single trait with defaults

> Formerly: Should `AppPlugin` be split into finer traits?

**Decision:** Single `AppPlugin` trait with default no-op implementations for optional
method groups. Do not split into separate traits.

**Precedent:** Bevy ECS (single `Plugin` trait, stable since v0.1), rustc/Clippy
(`LateLintPass` with 32 defaulted methods), Godot GDExtension (single entry trait +
virtual overrides). All serve many plugin authors with a single trait. VS Code's 25+
provider interfaces are justified at 1000s of third-party extensions but are overkill
for 5-10 internal workspace crates.

**Rationale:**
- A context-only plugin (TacView) returns `vec![]` from `intents()` and
  `Err(NotImplemented)` from `execute()`. The platform checks at activation time.
- `RemoteAppPlugin` proxy implements one trait, not three -- keeping the wire protocol
  1:1 with trait methods.
- Future splitting is non-breaking; merging split traits back is harder.
- The existing `RenderPlugin` split is correct and stays -- it is a genuinely
  orthogonal role, not a capability subset of `AppPlugin`.

### 10.2 Plugin configuration UX

> Formerly: How does the desktop UI discover and present per-plugin settings?

**Decision:** Defer to Phase 2+. Each plugin contributes a `default_config()` JSON
value and an `apply_config()` method. Configuration UI discovery is a Phase 2 concern
that does not affect the trait design. The typed relay (Phase 0.5) does not need
plugin configuration UX.

### 10.3 Intent conflict resolution

> Formerly: What happens when two plugins register phrases that match the same
> utterance?

**Decision:** Session-scoped plugin selection prevents this by construction. The
grammar composition strategy (section 6.3) remains the answer:

- Radio PTT on a DCS frequency → DCS plugin grammar only
- Dedicated music hotkey → music plugin grammar only
- General "assistant" activation → universal grammar (Rio handles disambiguation)
- No explicit scope → use the "primary" active plugin's grammar

No phrase mixing across plugins in the same Vosk grammar. This preserves recognition
accuracy and eliminates ambiguity at the source.

### 10.4 Plugin dependency ordering

> Formerly: Can a plugin depend on another plugin's context? What is the activation
> ordering contract?

**Decision:** No explicit dependencies. Shared context bus with reactive
`ContextAvailable` events. No activation ordering.

**Precedent:** Kubernetes (eventual consistency via reconciliation loops), Bevy ECS
(`.run_if(resource_exists::<T>)` run conditions), systemd (`Wants=` soft deps
separate from `After=` ordering), Home Assistant (`after_dependencies` soft ordering).

The strongest cross-system pattern: separate "I need this data" from "I need it loaded
before me." In Kiki's pub-sub architecture, this distinction collapses -- plugins
consume data from the bus, never call each other's methods.

**Concrete design -- 4 elements:**

1. **Presence metadata** in `UnifiedState`: each plugin section carries
   `connected_since: Option<String>` and `last_update: Option<String>` as RFC 3339
   UTC timestamps --
   distinguishes "not connected" from "connected but quiet."
2. **`ContextAvailable { plugin_id, sections }` event** on the existing broadcast bus
   -- reactive trigger for one-time initialization (e.g., TacView reading DCS theatre
   on first connect).
3. **No declared dependencies, no activation ordering.** Plugins activate in whatever
   order the registry processes them (local first, remote whenever they connect).
   Plugins operate in degraded mode until needed context appears.
4. **Optional `wants_context(&self) -> &[&str]`** hint on `AppPlugin` -- purely
   informational for health UI ("TacView: waiting for DCS connection"), never blocks
   activation.

**Circular dependencies are structurally impossible** because plugins consume data
from the shared bus, never hold references to each other.

### 10.5 Testing strategy

> Formerly: How are plugins tested?

**Decision:** Unchanged from the original position. Plugins are tested using existing
infrastructure patterns (`test_support` modules, mock backends, collecting sinks).
Test doubles (`MockPluginHandle`, `MockPluginContext`) are added incrementally as
plugins are built, not as upfront framework. The typed relay (Phase 0.5) is tested
with integration tests against mock DCS-BIOS UDP and VAICOM state sources.

### 10.6 Contract versioning

> Formerly: How are plugin-contributed schemas versioned alongside the platform?

**Decision:** MCP-style protocol version + LSP-style capability tolerance.

**Precedent:** MCP (date-based protocol version + per-session capability flags), LSP
(capability negotiation at `initialize`; ignore unknown capabilities), Protocol
Buffers (unknown fields preserved, missing fields get defaults).

**Concrete design:**

1. **`protocol_version: u32`** in `hello`/`welcome` (starting at `1`) -- bumps only
   when the message envelope structure changes (new auth flow, renamed message types).
   Schema changes inside context payloads do NOT bump this number.
2. **"Ignore unknown, default missing"** everywhere context is consumed. In Rust:
   `#[serde(default)]` on every context struct field. In TypeScript: optional chaining.
   Unknown fields from newer plugins pass through `UnifiedState` as-is.
3. **`context_schema_version: "1.0.0"`** in `hello` -- diagnostic only, never enforced
   at runtime. For debugging version mismatches during rolling upgrades.
4. **Central schemas in `contracts/plugins/{id}/`** -- the git repo IS the schema
   registry. CI validates test fixtures match. No runtime schema registry service.

| Scenario | What happens |
|----------|-------------|
| Platform expects `field_X`; plugin doesn't send it | Platform sees `None`/default. Feature gracefully degraded. |
| Plugin sends `field_Y` that platform doesn't know | Field passes through in JSON blob. Rio/UI ignore it. |
| Plugin sends new message type `foo_event` | Platform logs "unknown message type" at `warn`, drops message. |
| Wire envelope structure changes | `protocol_version` bumps. Mismatch caught at handshake. |

### 10.7 Token distribution UX

> Formerly: How does the user share the auth token between macOS platform and Windows
> PluginHost?

**Decision:** Defer UX design to Phase 0.5 implementation. The auth token mechanism
is established ([ADR-011](../adr/adr-011-ipc-auth-token.md)). For the typed relay,
the simplest approach is environment variable or config file on both machines. QR code
or UI-based pairing can be explored later for better UX.

### 10.8 UnifiedState schema evolution

> Formerly: How should the schema evolve from DCS-hardcoded to multi-plugin?

**Decision:** Typed platform envelope + plugin-keyed namespace map, following the
Kubernetes CRD / OpenTelemetry pattern. See [section 11](#11-unifiedstate-schema-evolution)
for the full design with JSON examples.

### Decisions requiring ADRs when accepted

The following design choices, currently embedded in this RFC, should be promoted to
formal ADRs when the RFC graduates:

- Plugin role split: `AppPlugin` + `RenderPlugin` as the two plugin roles
- Context ownership model: platform owns channels, grants `PluginHandle`
- Grammar composition strategy: session-scoped plugin selection, no phrase mixing
- Wire protocol topology: two connections per plugin host (control + audio)
- Typed relay as stepping stone to full plugin system
- Contract versioning: protocol version + ignore-unknown/default-missing

## 11. UnifiedState Schema Evolution

The current `unified-state.schema.json` has DCS-hardcoded top-level fields (`bios`,
`lua`, `comms`, `derived`, `status.dcs_bios`, etc.). Multi-plugin support requires a
`plugins` namespace map. This section defines the concrete evolution path.

**Precedent:** Kubernetes CRDs (typed envelope + per-type spec/status), OpenTelemetry
(Resource + InstrumentationScope + signal-specific data + Attributes), Redux slices
(feature-keyed state composition), Home Assistant (typed state + dynamic
extra_state_attributes).

### 11.1 Phase 0.5 schema (typed relay, DCS only)

No changes to `UnifiedState` or published JSON schemas. The relay transports existing
data formats into the same `WorldModel` update paths. The `kiki-transport` crate
introduces internal Rust wire types (`RelayToCore`, `CoreToRelay`) that are serialized
as JSON over WebSocket, but these are implementation types — not published contracts.
See section 9.1.3 for the contracts boundary.

**Domain event alignment:** The desktop UI reorganization introduces domain-scoped Tauri
events (`connectivity-changed`, `comms-changed`, `flight-context-changed`) that carry
subsets of the world-model state. These event payloads are designed with field naming
compatible with the `plugins.dcs.*` namespace defined in section 11.2, so that the
Phase 1 schema migration is a structural reorganization rather than a field renaming
exercise. The domain events themselves are a Tauri transport concern, not a schema
concern — they coexist with `UnifiedState` rather than replacing it.

### 11.2 Phase 1 schema (DCS plugin, behavioral parity)

Introduce `plugins` map alongside existing top-level fields. Existing fields become
**deprecated aliases** that the platform populates from the DCS plugin's contribution.
Zero consumer breakage.

```json
{
  "version": "3.0.0",
  "revision": 42,
  "status": {
    "platform": { "connected": true, "stale": false, "epoch": 1 },
    "plugins": {
      "dcs": {
        "healthy": true,
        "connected_since": "2026-04-03T10:00:00Z",
        "last_update": "2026-04-03T10:05:32Z",
        "sources": {
          "dcs_bios":      { "connected": true, "stale": false, "epoch": 5 },
          "vaicom_state":  { "connected": true, "stale": false, "epoch": 3 },
          "vaicom_events": { "connected": true, "stale": false, "epoch": 3 },
          "dcs_lua":       { "connected": true, "stale": false, "epoch": 2 }
        }
      }
    },
    "rio": { "connected": true, "stale": false, "epoch": 0 }
  },
  "snapshot": { "phase": "Enroute", "phase_confidence": 0.95 },

  "plugins": {
    "dcs": {
      "_schema": "urn:kiki:plugin:dcs:v1",
      "comms": { "mission": { "theatre": "Caucasus" }, "player": { "callsign": "Sniper 1-1" } },
      "bios": { "PLT_GEAR_LEVER": 1, "PLT_MASTER_ARM_SW": true },
      "lua":  { "ias_kts": 350, "altitude_ft": 15000, "aircraft_type": "F-14B" },
      "derived": { "power_state": "running", "phase": "Enroute", "phase_confidence": 0.95 }
    }
  },

  "audio": { "capture_active": true, "rms_level": 0.03, "ptt_active": false },

  "bios":    "<<DEPRECATED: alias of plugins.dcs.bios>>",
  "lua":     "<<DEPRECATED: alias of plugins.dcs.lua>>",
  "derived": "<<DEPRECATED: alias of plugins.dcs.derived>>",
  "comms":   "<<DEPRECATED: alias of plugins.dcs.comms>>"
}
```

In practice, the deprecated top-level fields (`bios`, `lua`, `derived`, `comms`)
contain the **same JSON objects** as their `plugins.dcs.*` counterparts — they are
duplicated data, not string redirects. Both copies are populated by the platform from
the DCS plugin's context. Rio and desktop continue reading top-level fields unchanged.

**Sunset condition:** The deprecated aliases are removed when the `UnifiedState`
schema bumps to version `4.0.0`. This happens either when Phase 2 begins (a second
plugin requires the `plugins` namespace) **or** after 6 months from Phase 1 deployment,
whichever comes first. The 6-month cap prevents indefinite dual-maintenance even if no
second plugin arrives.

**Note:** The current `unified-state.schema.json` uses `additionalProperties: false`
at the top level. Phase 1 must add `plugins` to the schema's `properties` to remain
valid. This is a non-breaking additive schema change.

### 11.3 Phase 2/3 schema (multi-plugin)

Legacy top-level aliases removed. Consumers must read from `plugins`.

```json
{
  "version": "4.0.0",
  "revision": 108,
  "status": {
    "platform": { "connected": true, "stale": false, "epoch": 1 },
    "plugins": {
      "dcs":   { "healthy": true, "connected_since": "...", "sources": { "dcs_bios": { "connected": true } } },
      "music": { "healthy": true, "connected_since": "...", "sources": {} }
    },
    "rio": { "connected": true, "stale": false, "epoch": 0 }
  },
  "snapshot": { "phase": "Enroute", "phase_confidence": 0.95 },

  "plugins": {
    "dcs": {
      "_schema": "urn:kiki:plugin:dcs:v1",
      "comms":   { "mission": { "theatre": "Caucasus" }, "player": { "callsign": "Sniper 1-1" } },
      "bios":    { "PLT_GEAR_LEVER": 1 },
      "lua":     { "ias_kts": 350, "altitude_ft": 15000 },
      "derived": { "power_state": "running", "phase": "Enroute" }
    },
    "music": {
      "_schema": "urn:kiki:plugin:music:v1",
      "now_playing": { "track": "Danger Zone", "artist": "Kenny Loggins", "progress_pct": 0.42, "state": "playing" },
      "queue_length": 12,
      "volume_pct": 75
    }
  },

  "audio": { "capture_active": true, "rms_level": 0.03, "ptt_active": false }
}
```

### 11.4 Consumer discovery

**Rio (TypeScript):** iterates `Object.keys(state.plugins)` to discover active
plugins. Each plugin's `_schema` URI lets Rio load generated TypeScript types. A
per-plugin context formatter map (`Map<string, (ctx: unknown) => string>`) builds AI
context strings.

```typescript
interface PluginContextMap {
  dcs: DcsPluginContext;       // generated from urn:kiki:plugin:dcs:v1
  music: MusicPluginContext;   // generated from urn:kiki:plugin:music:v1
  [key: string]: unknown;     // forward-compatible catch-all
}
```

**Desktop (Tauri/React):** typed selectors per known plugin
(`usePluginState("dcs", s => s.lua?.ias_kts)`). The state viewer renders any plugin's
context generically via `Object.entries`.

**SSE stream:** telemetry frames gain a `pluginId` field. Per-plugin update rates (DCS
at 4 Hz, music at 1 Hz). Only the changed plugin's data is sent per frame.

### 11.5 Schema design principles

- `plugins` is `Record<string, object>` with `additionalProperties` -- new plugins
  appear without envelope schema changes.
- Each plugin entry has `_schema` for consumer type resolution.
- `status.plugins` (health/connectivity) is separate from `plugins` content (domain
  state), following Kubernetes spec/status separation.
- `snapshot` and `audio` stay top-level as platform concerns.

## 12. RecipientClass Migration Strategy

`RecipientClass` is a closed 8-variant enum used across 34 files in 6 crates
(`kiki-core`, `kiki-speech`, `kiki-runtime`, `kiki-api`, `kiki-desktop`,
`kiki-dcs`). It is the highest-leverage coupling point for plugin extraction. This
section defines the migration path to an open, plugin-contributed identifier system.

**Precedent:** Kubernetes (hardcoded resource types → CRD-extensible `GroupVersionResource`
strings), CSS (closed property set → open `--*` custom properties), Rust serde
patterns (closed enum → newtype wrapper with well-known constants), SmolStr (inline
string for short identifiers, used as HashMap keys in rust-analyzer).

### 12.1 Target type

```rust
/// An interned, cheaply-cloneable recipient identifier.
/// Plugin-contributed; DCS built-in variants are `const` values.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RecipientId(SmolStr);

impl RecipientId {
    pub const fn new_inline(s: &str) -> Self { /* smol_str const ctor */ }

    // Well-known DCS constants
    pub const ATC: Self       = Self::new_inline("ATC");
    pub const CARRIER: Self   = Self::new_inline("Carrier");
    pub const AWACS: Self     = Self::new_inline("AWACS");
    pub const TANKER: Self    = Self::new_inline("Tanker");
    pub const FLIGHT: Self    = Self::new_inline("Flight");
    pub const GROUND_CREW: Self = Self::new_inline("GroundCrew");
    pub const JESTER: Self    = Self::new_inline("Jester");
    pub const JTAC: Self      = Self::new_inline("JTAC");

    pub const DCS_BUILTINS: &[Self] = &[
        Self::ATC, Self::CARRIER, Self::AWACS, Self::TANKER,
        Self::FLIGHT, Self::GROUND_CREW, Self::JESTER, Self::JTAC,
    ];

    pub fn as_str(&self) -> &str { &self.0 }
    pub fn is_dcs_builtin(&self) -> bool { Self::DCS_BUILTINS.contains(self) }
}
```

**Why `SmolStr`:** All 8 DCS names are <= 9 bytes (inline, zero heap allocation, O(1)
clone). HashMap lookup is ~5ns slower than enum at 8-entry maps -- irrelevant in a
200ms speech recognition path. Battle-tested as HashMap keys in rust-analyzer.

**Why flat string, not `{ plugin, class }`:** Current codebase uses `RecipientClass` as
opaque keys and display strings. Flat string preserves the JSON wire format (`"ATC"`
stays `"ATC"`). Plugin namespacing uses convention (`"music.assistant"`) if collision
avoidance is ever needed.

### 12.2 Exhaustiveness strategy

Loss of `match` exhaustiveness is the biggest ergonomic cost. Mitigation:

- Known-variant dispatch uses if-chains with an explicit unknown arm providing a
  sensible default (e.g., `AddressingPolicy::permissive_default()`).
- A `#[cfg(test)]` helper asserts all `DCS_BUILTINS` have explicit branches,
  catching regressions without compiler enforcement.

### 12.3 Phased PR sequence

Each PR maintains behavioral parity. JSON wire format unchanged throughout.

**PR 1: Introduce `RecipientId` alongside `RecipientClass` (kiki-core only)**
- Add `RecipientId` newtype in `routing.rs` next to existing enum.
- Add `smol_str` dependency.
- Implement `From<RecipientClass> for RecipientId` and
  `TryFrom<RecipientId> for RecipientClass`.
- Zero behavioral change. Both types coexist.

**PR 2: Migrate `IntentCatalog` to `RecipientId` keys (kiki-core)**
- Change `IntentCatalog` internal `HashMap<RecipientClass, _>` to
  `HashMap<RecipientId, _>`.
- JSON loader accepts any string, not just the 8 known ones.
- Downstream crates convert via `From` at the catalog API boundary.

**PR 3: Migrate kiki-speech (largest change, ~16 files)**
- `GrammarManager::grammar_by_class` → `HashMap<RecipientId, _>`.
- `AddressingPolicy::default_for()` from enum match to if-chain with default arm.
- `RecipientResolver`, `radio_session.rs`, `orchestrator.rs`, `finalizer.rs`,
  `universal_resolver.rs` updated mechanically.

**PR 4: Migrate API and runtime boundaries (kiki-api, kiki-runtime, kiki-desktop)**
- `RuntimeTrait::resolve_capabilities()` parameter to `Option<RecipientId>`.
- API server constructs `RecipientId` from query string directly.
- JSON wire format unchanged.

**PR 5: Remove `RecipientClass` enum (cleanup)**
- Delete `RecipientClass`, `define_recipient_classes!` macro.
- Add `From<RoutingCategory> for RecipientId`.
- Update documentation.

### 12.4 Performance impact

| Aspect | `RecipientClass` (enum) | `RecipientId(SmolStr)` | Delta |
|--------|------------------------|----------------------|-------|
| Size | 1 byte | 24 bytes | +23 bytes/instance |
| Clone | Copy (free) | memcpy 24 bytes (inline) | Negligible |
| Hash | discriminant | string hash (FxHash) | ~5ns slower |
| HashMap lookup | ~7ns | ~12ns | +5ns at 8-entry maps |

All deltas unmeasurable in the speech recognition context.

## 13. References

- [Roadmap item](../roadmap/pluggable-platform-architecture.md)
- [ADR-005 Headless Core Mode](../adr/adr-005-headless-core-mode.md)
- [ADR-009 Aircraft Data Architecture](../adr/adr-009-aircraft-data-architecture.md)
- [ADR-011 IPC Auth Token](../adr/adr-011-ipc-auth-token.md)
- [ADR-013 Dedicated Audio WebSocket](../adr/adr-013-dedicated-audio-websocket.md)
- [Architecture Overview](overview.md)
- [Core-Rio IPC](../ipc/core-rio.md)
- [Audio and PTT](audio-and-ptt.md)
- [VR System](vr-system.md)

### Precedent sources for resolved decisions

- **OQ #1 (trait granularity):** Bevy ECS Plugin trait, rustc LateLintPass, VS Code
  extension API, Home Assistant entity domains, Godot GDExtension
- **OQ #4 (dependency ordering):** Eclipse/OSGi, Kubernetes controllers, Home
  Assistant `after_dependencies`, Bevy system ordering, systemd unit deps
- **OQ #6 (contract versioning):** MCP protocol versioning, LSP capability
  negotiation, Protocol Buffers evolution, Avro schema registry, JSON Schema evolution
- **OQ #8 (schema evolution):** Kubernetes CRDs, OpenTelemetry signal model, Redux
  slices, Home Assistant entity state, Grafana data frames
- **Section 8.6 (typed relay):** Docker/LXC evolution, Synergy/Barrier, Moonlight/
  Sunshine, PulseAudio vs PipeWire, YAGNI/Rule of Three
- **Section 12 (RecipientClass):** Kubernetes resource types, CSS custom properties,
  SmolStr/rust-analyzer, serde open enum patterns

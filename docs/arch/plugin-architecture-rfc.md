# Plugin Architecture RFC

> **Status:** Draft -- not yet accepted. This document captures the design exploration
> and agent review findings. It will be refined through iteration before graduating to
> an accepted architecture doc and ADR(s).
>
> **Roadmap item:**
> [pluggable-platform-architecture.md](../roadmap/pluggable-platform-architecture.md)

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

**Sketch (not final -- see open questions):**

```rust
#[async_trait]
trait AppPlugin: Send + Sync + 'static {
    fn id(&self) -> &str;
    fn display_name(&self) -> &str;

    // --- Context ---
    fn context_schema(&self) -> serde_json::Value;   // JSON Schema

    // --- Intents ---
    fn intents(&self) -> Vec<IntentDefinition>;
    fn recipients(&self) -> Vec<RecipientDefinition>; // plugin-contributed recipients

    // --- Validation ---
    fn validate(&self, intent: &MatchedIntent, ctx: &PluginContext)
        -> Result<(), BlockedReason>;

    // --- Execution ---
    async fn execute(&self, intent: &MatchedIntent, ctx: &PluginContext)
        -> Result<ExecutionResult, PluginError>;

    // --- Lifecycle ---
    fn on_activate(&mut self, handle: PluginHandle) -> Result<(), PluginError>;
    fn on_deactivate(&mut self);

    // --- Health ---
    fn health(&self) -> PluginHealth;

    // --- Configuration ---
    fn default_config(&self) -> serde_json::Value;
    fn apply_config(&mut self, config: serde_json::Value) -> Result<(), PluginError>;
}
```

Context publishing is inverted: the platform grants a `PluginHandle` at activation that
contains a `broadcast::Sender<ContextUpdate>`. The plugin publishes through it. The
platform owns the channel and fans out to consumers. This matches the existing pattern
in `RuntimeWiring` where all `broadcast::Sender` handles are runtime-owned.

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

The control connection maps closely to the existing
[Core-Rio WebSocket protocol](../ipc/core-rio.md) (`handshake`, `tool_request`,
`tool_response`). The audio connection follows the existing
[dedicated audio WebSocket](../ipc/desktop-rio-audio.md) pattern (port 7202). The wire
formats are already designed -- they need to be generalized from Rio-specific to
plugin-generic. Schema generalization is deferred to Phase 2 when the protocol is
implemented.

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
- Audio streaming: ~5-10ms LAN latency per frame, well within tolerance
- Audio bandwidth: ~48 KB/s per direction (24kHz PCM16 mono); ~96 KB/s bidirectional
  peak during simultaneous capture + playback
- Recognition happens locally on macOS after receiving the stream
- The user already waits for voice recognition (~200-500ms); network adds ~10ms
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

1. **`kiki-api::WorldModel`** directly imports `kiki-dcs` types. Every `update_from_*`
   method is DCS-concrete. The Cargo dependency must be inverted (`kiki-dcs` depends on
   the API traits, not the other way around). This is already tracked as tech debt
   ([api-worldmodel-coupling](../tech-debt/api-worldmodel-coupling.md)).
2. **`RecipientClass`** is a closed 8-variant enum used as HashMap keys, grammar
   partition keys, session mode selectors, and API serialization boundaries across 5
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
- **Error isolation**: `catch_unwind` + per-plugin error boundaries. A panicking plugin
  must not crash the platform.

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
- **Hard prerequisite**: resolve
  [api-worldmodel-coupling](../tech-debt/api-worldmodel-coupling.md) tech debt before
  beginning Phase 1.

## 9. Phased Delivery

Delivery sequencing details and exit criteria live in the
[roadmap item](../roadmap/pluggable-platform-architecture.md). This section captures
the high-level phase ordering rationale.

**Phase 0 (hard gate):** Resolve
[api-worldmodel-coupling](../tech-debt/api-worldmodel-coupling.md) -- extract
`WorldModel` from `kiki-api` behind traits, remove direct `kiki-dcs` imports. This is
the only sequential prerequisite. Second aircraft, rule engine data-driven migration,
and voice control flight-phase filtering can proceed concurrently.

**Phase 1:** Define `AppPlugin`, `RenderPlugin`, `PluginRegistry` traits. Wrap DCS as
the first `AppPlugin`. Runtime assembles through plugin registry. Behavioral parity
with existing DCS integration.

**Phase 2:** Remote plugin transport -- the primary motivation for this RFC. Implement
`RemoteAppPlugin`/`RemoteRenderPlugin` WebSocket proxies, `PluginHost` binary for
Windows, and audio streaming for remote mic/speakers. Validate: macOS brain + Windows
DCS/VR over LAN.

**Phase 3:** First non-DCS plugin (if a concrete use case emerges). Validates that
the traits generalize beyond flight sim.

**Phase 4:** Additional plugins and renderers as independent efforts.

The network split (Phase 2) is sequenced before the first non-DCS plugin (Phase 3)
because cross-platform deployment is the primary concrete driver. The music plugin and
other non-sim integrations are hypothetical; the macOS/Windows split is a real
deployment need. Prove the hard thing early.

## 10. Open Questions

These need resolution before this RFC graduates to an accepted architecture:

1. **Should `AppPlugin` be split into finer traits?** (ContextProvider +
   IntentProvider + Executor) vs single trait with default implementations. Single is
   simpler for plugin authors; split is more flexible for the platform. The current
   lean is toward a single trait with defaults for optional methods.
2. **Plugin configuration UX**: how does the desktop UI discover and present per-plugin
   settings? Does each plugin contribute a settings schema for auto-generated UI?
3. **Intent conflict resolution policy**: when two plugins register phrases that could
   match the same utterance, what is the canonical disambiguation behavior? The current
   design prevents this by construction (session-scoped grammar), but edge cases need
   exploration.
4. **Plugin dependency ordering**: can a plugin depend on another plugin's context?
   (e.g., a TacView debrief plugin that reads DCS mission context). If so, what is the
   activation ordering contract?
5. **Testing strategy**: plugins are tested using the existing test infrastructure
   patterns (`test_support` modules, mock backends, collecting sinks). Specific test
   doubles (`MockPluginHandle`, `MockPluginContext`) will be added incrementally as
   plugins are built, not as upfront framework.
6. **Contract versioning**: how are plugin-contributed schemas versioned alongside the
   platform? What happens when a plugin's context schema changes?
7. **Token distribution UX for cross-machine deployment**: how does the user share the
   auth token between the macOS platform and the Windows PluginHost on first setup?
8. **`UnifiedState` schema evolution**: the current schema has DCS-hardcoded top-level
   fields. When a second plugin arrives (Phase 2/3), this must gain a `plugins` map
   with per-plugin context sections. This is a contract-breaking change affecting Rio,
   desktop, and codegen.

### Decisions requiring ADRs when accepted

The following design choices, currently embedded in this RFC, should be promoted to
formal ADRs when the RFC graduates:

- Plugin role split: `AppPlugin` + `RenderPlugin` as the two plugin roles
- Context ownership model: platform owns channels, grants `PluginHandle`
- Grammar composition strategy: session-scoped plugin selection, no phrase mixing
- Wire protocol topology: two connections per plugin host (control + audio)

## 11. References

- [Roadmap item](../roadmap/pluggable-platform-architecture.md)
- [ADR-005 Headless Core Mode](../adr/adr-005-headless-core-mode.md)
- [ADR-009 Aircraft Data Architecture](../adr/adr-009-aircraft-data-architecture.md)
- [Architecture Overview](overview.md)
- [Core-Rio IPC](../ipc/core-rio.md)
- [Audio and PTT](audio-and-ptt.md)
- [VR System](vr-system.md)
- [api-worldmodel-coupling debt](../tech-debt/api-worldmodel-coupling.md)

# UI Desktop Architecture

## Data Flow

Rio client mode follows a separate bootstrap branch: `main.rs` installs
`ClientState` without constructing `RuntimeWiring` or probing local Core ports.
`client.rs` preserves the Tauri snapshot/command surface. Its private
`client_transport.rs` worker validates and attaches to Rio's Unix socket, owns
the bounded command writer and deadlines, and calls `native_media.rs` only
after matching admission. React polls the existing snapshot every 200 ms and
holds no socket or media authority. End, mode change and quit signal local
media revocation before remote cleanup; the worker retains bounded shutdown
ownership and reports cleanup failures through recovery state.

The local-runtime branch remains:

```text
main()
    ↓ (resolves NetworkConfig via kiki_core::bootstrap::resolve_network_config)
kiki_runtime::wiring::RuntimeWiring::new(rt, network)
    ├─ constructs reusable runtime subsystems
    ├─ starts CoreRuntime and shared world-model state
    └─ returns handles for desktop attachment

crate::wiring::wire_tauri(app)
    ├─ restore settings
    ├─ optionally wire VR (Windows)
    ├─ attach Tauri UX sink + event bus
    ├─ start runtime services
    ├─ forward captured-binding notifications and heartbeat events
    └─ register AppState / PreviewProcess for Tauri commands

Tauri commands
    ├─ call runtime-backed services through AppState
    ├─ expose desktop-only helpers (env editing, preview launch, window/tray actions)
    └─ surface runtime state to the frontend
```

## RuntimeWiring Initialization Dependency Graph

`RuntimeWiring::new` constructs every subsystem in a specific order (~200 lines).
This is inherent complexity — many subsystems, many Arc clones — but the
constructor runs exactly once at startup.

The full stage dependency DAG and ordering invariants are documented in the
`RuntimeWiring::new` doc comment in [`wiring.rs`](wiring.rs). That is the
single source of truth — consult it when modifying initialization order.

## Runtime Wiring Stages (Canonical)

Source of truth for canonical stage labels: `wiring.rs`.

| Stage Label | Owner Boundary |
|---|---|
| Stage BOOTSTRAP — Runtime Bootstrap | `RuntimeWiring::new` |
| Stage CONTEXT — Workspace and Model Context | `RuntimeWiring::new` |
| Stage SERVICES — Independent Device and Process Services | `RuntimeWiring::new` |
| Stage SPEECH_PIPELINE — Speech Recognition Pipeline | `RuntimeWiring::new` |
| Stage SPEECH_HEALTH — Speech Health Gate | `RuntimeWiring::new` |
| Stage INTEGRATION — Cross-Service Integration | `RuntimeWiring::new` |

**Design choice:** The dependency graph is documented via phase comments and a
doc-comment DAG rather than a builder pattern. A builder would add indirection
and an "uninitialized" intermediate state for what is a linear, run-once
construction path. The real need is clarity, not abstraction.

`wire_tauri()` is a desktop adapter layered on top of the canonical runtime
stages above; it is intentionally not part of the runtime crate's canonical
stage table.

## Key Design Decisions

### 1. PTT Event Coalescing

The event loop drains all pending events after the first `recv()` and processes only the final one:

```rust
let first_event = rx.recv().await;  // block until at least one arrives
let mut drained = 0u32;
while let Ok(next) = rx.try_recv() {  // non-blocking drain
    event = next;
    drained += 1;
}
```

**Why**: Rapid button toggles (debounce, UI testing) can queue multiple events. Processing only the final state avoids duplicated bridge operations and reduces latency.

### 2. Lazy Bridge Reconnection

The bridge does **not** connect at startup. Instead:
- Connection attempt made only when PTT is pressed (`should_connect` flag)
- If Rio is not running, graceful error: "audio bridge will connect on PTT press"
- Reconnection is transparent to user

**Why**: Rio may not be ready at desktop-app startup. Lazy connect decouples the desktop app from Rio readiness.

### 3. Two-Stage Grammar Swap

Grammar swap occurs in two phases:
1. **On PTT press**: `SpeechHandle::press()` loads the context-specific grammar (based on radio recipient class: ATC, Carrier, etc.)
2. **On PTT release**: Audio processing stops, `SpeechHandle::release()` finalizes recognition, then `PttDispatcher::dispatch()` routes the result

**Why**: Minimizes latency between button press and grammar readiness. Swap is context-aware using `RadioContext` (frequency, recipient name).

### 4. VrOverlayHandle Isolation (Windows)

VrOverlayHandle is spawned on a **dedicated thread** because:
- COM types from `kiki_vr` are `!Send` (thread-local)
- Main async task cannot directly call VR methods
- Solution: dedicated `std::thread` with broadcast channel receiver

```rust
// Main task spawns VrOverlayHandle (handles its own thread)
let vr_handle = Arc::new(kiki_vr::VrOverlayHandle::new(&vr_settings));

// VR payload receiver task
let mut overlay_rx = overlay_tx.subscribe();
tauri::async_runtime::spawn(async move {
    loop {
        match overlay_rx.recv().await {
            Ok(payload) => {
                let _ = vr_handle.send(kiki_vr::handle::VrCommand::Payload(payload));
            }
            // ...
        }
    }
});
```

### 5. Non-Blocking Audio Callback

`MixerHandle` implements `AudioPlaybackSink`, allowing core runtime to write audio without blocking:

```rust
impl AudioPlaybackSink for MixerHandle {
    fn write_samples(&self, pcm16_bytes: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
        let mut state = self.state.lock();     // Mutex<RioWriteState> — writer side only
        state.write_samples(pcm16_bytes)      // resamples then pushes to VecDeque (Rio) or SPSC (SFX/System)
    }
}
```

**Why**: Core audio processing must not block on UI/device I/O. For the Rio lane, the
writer side holds a `Mutex<RioWriteState>` for resampling and pushes resampled f32 samples
into an unbounded `VecDeque` — this call never blocks regardless of output device state.
The dedicated `rio-audio-drain` thread then feeds the SPSC `HeapRb` ring buffer with
backpressure, parking when the ring buffer is full rather than dropping samples. The CPAL
callback reads from the consumer side of the SPSC `HeapRb` with zero mutex acquisitions
per frame. SFX and System lanes push directly to their SPSC ring buffers without a drain
thread.

### 6. Current Ownership Boundary

```
┌──────────────────────────────────────────┐
│ Desktop Tauri shell                      │
│ ├─ main.rs: bootstrap, tray, invoke map  │
│ ├─ wiring.rs: RuntimeWiring attachment   │
│ ├─ commands/: desktop IPC surface        │
│ ├─ ux_events.rs / overlay_bridge.rs      │
│ ├─ env_config.rs: config editing bridge  │
│ └─ re-export seams: audio/ptt/etc.       │
└──────────────────────────────────────────┘
              ↓ (owns, calls)
┌──────────────────────────────────────────┐
│ Reusable runtime crates                  │
│ ├─ kiki-runtime: wiring, PTT, audio, WS  │
│ ├─ kiki-speech: actor, parsing, dispatch │
│ ├─ kiki-api: unified state projection    │
│ ├─ kiki-vr: overlay handle and profiles  │
│ ├─ kiki-tools: DCS path detection        │
│ └─ kiki-core: config, contracts, paths   │
└──────────────────────────────────────────┘
```

**Desktop owns**: Tauri bootstrap, tray/window behavior, `AppState` registration, desktop-only command handlers, preview-process lifecycle, and translation between runtime events and frontend events.

**Desktop adapters**: `wiring.rs`, `ux_events.rs`, `overlay_bridge.rs`, `env_config.rs`, and the small re-export modules exist to bind reusable services to Tauri APIs. They are integration seams, not the primary home of business logic.

**Reusable crates own**: runtime construction, speech recognition and dispatch, world-model state, shared contracts/configuration, VR runtime behavior, and DCS/tooling logic.

## Non-Obvious Constraints

### 1. !Send COM Types on Windows

`kiki_vr::VrOverlayHandle` cannot cross thread boundaries. Solution:
- Spawn dedicated thread at startup
- VrOverlayHandle manages its own thread internally (or created on dedicated thread)
- Main task uses broadcast channel to send commands

**Symptom if violated**: Compile-time error (`VrOverlayHandle: !Send`).

### 2. Audio Callback Must Be Non-Blocking

The callback invoked by `CoreRuntime::set_audio_playback()` is called from the speech recognition thread:

```rust
let playback_handle = Arc::new(MixerHandle::new(rio_write_state));
tauri::async_runtime::block_on(async {
    let mut rt = core_runtime.write().await;
    rt.set_audio_playback(Some(playback_handle));
});
```

**Constraint**: `write_samples()` must not:
- Block on network I/O
- Acquire heavy locks (use `parking_lot::Mutex`)
- Call blocking Tauri APIs

**Why**: Blocking causes audio dropouts and intent recognition latency spikes.

### 3. PTT Channel Context Availability

Radio context (frequency, recipient) is resolved from `WorldModel` **on press**, not at runtime creation:

```rust
let rctx = {
    let model = world_model_for_ptt.read().await;
    model.resolve_radio_context(radio_index)
};
```

**Why**: Radio state is dynamic (pilot tunes to different frequency during mission). Must snapshot at press time.

### 4. Bridge Reconnection Race Condition

Two checks prevent double-connection:

```rust
let should_connect = {
    let mut client = bridge_events.lock().await;
    if client.is_connected_and_alive() {
        false  // already connected
    } else {
        client.mark_disconnected();
        true   // initiate reconnect
    }
};

if should_connect {
    let url = { /* clone connect_url from locked client, then drop lock */ };
    let new_connection = BridgeClient::connect_ws(&url).await?;
    let mut client = bridge_events.lock().await;
    if client.is_connected_and_alive() {
        // Concurrent connection won, abort new one
        new_connection.writer_handle.abort();
    } else {
        client.install_writer(...);  // install new one
    }
}
```

**Why**: Two rapid PTT presses could both attempt bridge reconnection. Second check ensures only one writer is active.

## Thread Model

| Thread/Task                              | Purpose                                 | Sync Primitives                                    |
|------------------------------------------|-----------------------------------------|----------------------------------------------------|
| Main thread (Tauri setup)                | App init, `RuntimeWiring::new` + `wire_tauri()` | Tokio runtime enter guard                   |
| PTT event loop (async task)              | PTT press/release orchestration         | TokioMutex<BridgeClient>, RwLock<WorldModel>, parking_lot::Mutex<SessionOwner> |
| Bridge writer (async task)               | Exclusive WebSocket write half          | mpsc channels                                      |
| Audio capture drain (dedicated thread)   | Resamples + distributes chunks (24kHz/16kHz) | parking_lot::Mutex, ring buffer                |
| CPAL audio callback (OS callback)        | Mic input → ring buffer                 | ringbuf producer                                   |
| `rio-audio-drain` (dedicated thread)     | Feeds Rio `VecDeque` → SPSC `HeapRb` with backpressure (`park_timeout 5ms` when full) | `VecDeque`, `HeapRb` producer, `AtomicBool` flush flag |
| CPAL output stream (OS callback)         | Mixer lane mixing → speaker output      | lock-free SPSC ring buffer (`HeapRb` consumers)    |
| VR overlay receiver (async task, Windows)| overlay_tx → VrCommand dispatching      | broadcast channel                                  |
| Joystick listener (dedicated thread)     | gilrs button polling → PttHandler events| mpsc event channel                                 |
| Fallback sender (async task)             | Sends audio to agent for fallback       | mpsc channel                                       |
| Transcript emitter (async task)          | Core transcript → Tauri frontend        | broadcast channel                                  |
| Agent status emitter (async task)        | Core agent status → Tauri frontend      | broadcast channel                                  |
| Partial transcript forwarder (per-session) | SpeechHandle partials → frontend + VR | watch channel                                      |
| Backpressure monitor (per-session)       | Polls audio drop counters every 200ms   | parking_lot::Mutex                                 |
| Test recognition audio producer (async)  | Feeds captured audio → speech actor     | AtomicU64 generation counter                       |

## Shutdown Sequence

1. Tauri defers the first Quit request while the app is running and keeps
   subsequent requests on the same shutdown operation. On macOS, the local
   Runtime installs AppKit's cancellable termination callback on the existing
   Tao delegate. Menu Quit, Cmd+Q, and Dock Quit use this callback to reach
   Tauri's exit request before AppKit commits to termination.
2. Desktop closes Runtime audio, Rio launch, and Windows VR command admission
   before awaiting cleanup, ends the Desktop client session, and signals
   CoreRuntime shutdown.
3. Runtime joins capture and output cleanup, including a device replacement
   already in progress. Speech, Rio, and the Windows VR worker and its
   forwarding tasks retire concurrently with audio.
4. Desktop waits five seconds before logging that cleanup is still pending.
   The owned operation continues and exits only after the required results
   confirm completion. An unconfirmed result is logged and keeps the app open.
   On Windows, the tray tooltip and window title also report pending or failed
   shutdown. Show still opens the existing window during cleanup.

## Performance Considerations

- **PTT latency**: ~100–300ms (capture preroll + grammar swap + network latency to bridge)
- **Audio callback blocking**: Must complete in < 5ms (one 48kHz audio frame)
- **Bridge writer timeout**: 5s per send (prevents deadlock on network hang)
- **Event coalescing**: Reduces redundant bridge operations by 90%+ in stress test

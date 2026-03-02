# UI Desktop Architecture

## Data Flow

```
main()
  ↓
RuntimeWiring::new(handle)
  ├─ CoreRuntime::start_with_runtime()
  │   └─ Initializes SpeechHandle, WorldModel, audio playback sink
  ├─ AudioMixer, AudioCapture, PttHandler initialization
  ├─ BridgeClient wired with audio chunk observer
  └─ SessionOwner mutex (Idle | Ptt | Test)

RuntimeWiring::wire_tauri(app)
  ├─ Install Tauri managed state (AppState)
  ├─ VR overlay setup (Windows): VrOverlayHandle on dedicated thread
  ├─ Joystick listener (dedicated thread via gilrs)
  ├─ PTT event loop spawned (async task)
  ├─ Transcript emitter (async task)
  └─ Agent status emitter (async task)

PTT Event Loop (ptt/event_loop.rs)
  ├─ Wait for PttEvent (press/release)
  ├─ Drain and coalesce stale events
  ├─ On press:
  │   ├─ Abort stale session (if any)
  │   ├─ Guard: skip if SessionOwner != Idle
  │   ├─ Start audio capture (if not already)
  │   ├─ Drain pending chunks + capture preroll
  │   ├─ Emit PTT SFX
  │   ├─ Update ActiveTx watch channel
  │   ├─ Resolve radio context (frequency, recipient)
  │   ├─ Check has_listener (skip if no listener on freq)
  │   ├─ Call SpeechHandle::press(rctx)
  │   ├─ Feed preroll samples to Vosk
  │   ├─ Start audio capture producer (bridge client)
  │   ├─ Background WS reconnect (lazy, non-blocking)
  │   ├─ Send WS start command (if connected)
  │   ├─ Spawn partial transcript forwarder task
  │   └─ Spawn backpressure monitor task
  └─ On release:
      ├─ Abort partial + backpressure tasks
      ├─ Play PttReleased SFX
      ├─ Stop audio capture + get remaining samples
      ├─ Push remaining audio to speech handle
      ├─ SpeechHandle::release() → RecognitionResult
      ├─ PttDispatcher::dispatch(result, radioCtx) → DispatchOutcome
      ├─ Emit recognition UX events
      ├─ Log differential latency breakdown
      ├─ Emit ptt_session_end event
      └─ Clear ActiveTx → None

Audio Pipeline
  ├─ AudioCapture (main task): WASAPI mic input → ring buffer with preroll
  ├─ BridgeClient observer: on_audio_chunk_24k() → feeds SpeechHandle
  └─ SpeechHandle (core):
      ├─ Resample 24kHz → 16kHz
      ├─ Feed to RecognizerBackend (Vosk)
      ├─ Grammar swap on PTT press (two-stage)
      └─ On release: dispatch intent or fallback to agent service

Audio Playback (Agent Responses)
  ├─ CoreRuntime calls MixerHandle::write_samples()
  ├─ MixerHandle delegates to AudioMixer::write_samples(lane=Agent)
  └─ Mixer outputs to WASAPI playback device

Overlay (Windows)
  ├─ CoreRuntime emits VR payloads via broadcast channel (overlay_tx)
  ├─ VrOverlayHandle task receives payloads
  └─ Sends VrCommand to !Send thread-local handle
```

## RuntimeWiring Initialization Dependency Graph

`RuntimeWiring::new()` constructs every subsystem in a specific order (~200 lines).
This is inherent complexity — many subsystems, many Arc clones — but the
constructor runs exactly once at startup.

The full stage dependency DAG and ordering invariants are documented in the
`RuntimeWiring::new()` doc comment in [`wiring.rs`](wiring.rs). That is the
single source of truth — consult it when modifying initialization order.

## Runtime Wiring Stages (Canonical)

Source of truth for canonical stage labels: `src/ui-desktop/wiring.rs`.

| Stage Label | Owner Boundary |
|---|---|
| Stage BOOTSTRAP — Runtime Bootstrap | `RuntimeWiring::new()` |
| Stage CONTEXT — Workspace and Model Context | `RuntimeWiring::new()` |
| Stage SERVICES — Independent Device and Process Services | `RuntimeWiring::new()` |
| Stage SPEECH_PIPELINE — Speech Recognition Pipeline | `RuntimeWiring::new()` |
| Stage SPEECH_HEALTH — Speech Health Gate | `RuntimeWiring::new()` |
| Stage INTEGRATION — Cross-Service Integration | `RuntimeWiring::new()` |
| Stage UI_ATTACH — UI Runtime Attachment (Tauri) | `RuntimeWiring::wire_tauri()` |

**Design choice:** The dependency graph is documented via phase comments and a
doc-comment DAG rather than a builder pattern. A builder would add indirection
and an "uninitialized" intermediate state for what is a linear, run-once
construction path. The real need is clarity, not abstraction.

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
- If agent service is not running, graceful error: "audio bridge will connect on PTT press"
- Reconnection is transparent to user

**Why**: Agent service may not be ready at launcher startup. Lazy connect decouples launcher from agent readiness.

### 3. Two-Stage Grammar Swap

Grammar swap occurs in two phases:
1. **On PTT press**: `SpeechHandle::press()` loads the context-specific grammar (based on radio recipient class: ATC, Carrier, etc.)
2. **On PTT release**: Audio processing stops, `SpeechHandle::release()` finalizes recognition, then `PttDispatcher::dispatch()` routes the result

**Why**: Minimizes latency between button press and grammar readiness. Swap is context-aware using `RadioContext` (frequency, recipient name).

### 4. VrOverlayHandle Isolation (Windows)

VrOverlayHandle is spawned on a **dedicated thread** because:
- COM types from `jarvis_vr` are `!Send` (thread-local)
- Main async task cannot directly call VR methods
- Solution: dedicated `std::thread` with broadcast channel receiver

```rust
// Main task spawns VrOverlayHandle (handles its own thread)
let vr_handle = Arc::new(jarvis_vr::VrOverlayHandle::new(&vr_settings));

// VR payload receiver task
let mut overlay_rx = overlay_tx.subscribe();
tauri::async_runtime::spawn(async move {
    loop {
        match overlay_rx.recv().await {
            Ok(payload) => {
                let _ = vr_handle.send(jarvis_vr::handle::VrCommand::Payload(payload));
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
        let mixer = self.mixer.lock();  // parking_lot::Mutex — very fast
        mixer.write_samples(AudioLane::Agent, pcm16_bytes)
    }
}
```

**Why**: Core audio processing must not block on UI/device I/O. Mixer queue decouples core from playback timing.

### 6. Refactoring Boundary

```
┌──────────────────────────────────────────┐
│ UI Desktop                               │
│ ├─ main.rs: Lifecycle, window, tray      │
│ ├─ wiring.rs: RuntimeWiring (subsystem   │
│ │   init, Tauri state install)            │
│ ├─ ptt/event_loop.rs: PTT orchestrator   │
│ ├─ commands/: Tauri @command handlers    │
│ ├─ audio/: Capture, mixer, SFX adapters  │
│ └─ bridge/: WS client to agent service   │
└──────────────────────────────────────────┘
              ↓ (owns, calls)
┌──────────────────────────────────────────┐
│ Core (naval_aviation_core)               │
│ ├─ CoreRuntime                           │
│ ├─ SpeechHandle (actor)                  │
│ ├─ PttDispatcher (dispatch orchestrator) │
│ ├─ WorldModel                            │
│ └─ Business logic                        │
└──────────────────────────────────────────┘
```

**UI owns**: Lifecycle, wiring, I/O adapters, PTT event orchestration.
**Core owns**: Intent recognition, command dispatch, state management.

## Non-Obvious Constraints

### 1. !Send COM Types on Windows

`jarvis_vr::VrOverlayHandle` cannot cross thread boundaries. Solution:
- Spawn dedicated thread at startup
- VrOverlayHandle manages its own thread internally (or created on dedicated thread)
- Main task uses broadcast channel to send commands

**Symptom if violated**: Compile-time error (`VrOverlayHandle: !Send`).

### 2. Audio Callback Must Be Non-Blocking

The callback invoked by `CoreRuntime::set_audio_playback()` is called from the speech recognition thread:

```rust
let playback_handle = Arc::new(MixerHandle { mixer: audio_mixer.clone() });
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
    let new_connection = BridgeClient::connect_ws(...).await?;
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
| Main thread (Tauri setup)                | App init, `RuntimeWiring::new()` + `wire_tauri()` | Tokio runtime enter guard                 |
| PTT event loop (async task)              | PTT press/release orchestration         | TokioMutex<BridgeClient>, RwLock<WorldModel>, parking_lot::Mutex<SessionOwner> |
| Bridge writer (async task)               | Exclusive WebSocket write half          | mpsc channels                                      |
| Audio capture drain (dedicated thread)   | Resamples + distributes chunks (24kHz/16kHz) | parking_lot::Mutex, ring buffer                |
| CPAL audio callback (OS callback)        | Mic input → ring buffer                 | ringbuf producer                                   |
| CPAL output stream (OS callback)         | Mixer lane mixing → speaker output      | parking_lot::Mutex                                 |
| VR overlay receiver (async task, Windows)| overlay_tx → VrCommand dispatching      | broadcast channel                                  |
| Joystick listener (dedicated thread)     | gilrs button polling → PttHandler events| mpsc event channel                                 |
| Fallback sender (async task)             | Sends audio to agent for fallback       | mpsc channel                                       |
| Transcript emitter (async task)          | Core transcript → Tauri frontend        | broadcast channel                                  |
| Agent status emitter (async task)        | Core agent status → Tauri frontend      | broadcast channel                                  |
| Partial transcript forwarder (per-session) | SpeechHandle partials → frontend + VR | watch channel                                      |
| Backpressure monitor (per-session)       | Polls audio drop counters every 200ms   | parking_lot::Mutex                                 |
| Test recognition audio producer (async)  | Feeds captured audio → speech actor     | AtomicU64 generation counter                       |

## Shutdown Sequence

1. **User triggers app quit** (tray menu or window close)
2. **`app.run()` closure** detects `RunEvent::ExitRequested` or `RunEvent::Exit`
3. **AtomicBool guard** prevents double-shutdown on rapid close
4. **`shutdown_tx.send(())`** broadcasts to CoreRuntime
5. **`SpeechHandle::shutdown()`** called (block_on async)
6. **CoreRuntime receives shutdown** → tears down VAICOM, DCS-BIOS, WebSocket server
7. **PTT event loop exits**: channel closes when sender dropped
8. **Process cleanup**: Agent subprocess killed by Job Object (Windows) / process group (Unix)
9. **App exits**

## Performance Considerations

- **PTT latency**: ~100–300ms (capture preroll + grammar swap + network latency to bridge)
- **Audio callback blocking**: Must complete in < 5ms (one 48kHz audio frame)
- **Bridge writer timeout**: 5s per send (prevents deadlock on network hang)
- **Event coalescing**: Reduces redundant bridge operations by 90%+ in stress test

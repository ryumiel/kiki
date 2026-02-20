# UI Desktop Architecture

## Data Flow

```
main()
  ↓
Tauri::Builder::setup()
  ├─ CoreRuntime::start_with_runtime()
  │   └─ Initializes IntentRecognitionPipeline, WorldModel, audio playback sink
  ├─ AudioMixer, AudioCapture, PttHandler initialization
  ├─ BridgeClient wired with audio chunk observer
  ├─ VR overlay setup (Windows): VrOverlayHandle on dedicated thread
  └─ PTT event loop spawned (async task)

PTT Event Loop (main.rs lines 996–1314)
  ├─ Wait for PttEvent (press/release)
  ├─ Drain and coalesce stale events
  ├─ On press:
  │   ├─ Start audio capture (if not already)
  │   ├─ Emit PTT SFX
  │   ├─ Update ActiveTx watch channel
  │   ├─ Resolve radio context (frequency, recipient)
  │   ├─ Call IntentRecognitionPipeline::on_press()
  │   ├─ Lazy-reconnect bridge (if needed)
  │   └─ Start audio streaming to bridge
  └─ On release:
      ├─ Call IntentRecognitionPipeline::on_release() (dispatches intent)
      ├─ Update ActiveTx → None
      └─ Stop audio streaming to bridge

Audio Pipeline
  ├─ AudioCapture (main task): WASAPI mic input → ring buffer with preroll
  ├─ BridgeClient observer: on_audio_chunk_24k() → feeds IntentRecognitionPipeline
  └─ IntentRecognitionPipeline (core):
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
1. **On PTT press**: `IntentRecognitionPipeline::on_press()` loads the context-specific grammar (based on radio recipient class: ATC, Carrier, etc.)
2. **On PTT release**: Audio processing stops, intent dispatching begins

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
┌─────────────────────────────────────┐
│ UI Desktop (main.rs)                │
│ ├─ Lifecycle: window, tray, process │
│ ├─ Wiring: connect channels         │
│ ├─ Adapters: MixerHandle, PTT loop  │
│ └─ IPC: Tauri @command handlers     │
└────────────────────────────────────┘
              ↓ (owns, calls)
┌─────────────────────────────────────┐
│ Core (naval_aviation_core)          │
│ ├─ CoreRuntime                      │
│ ├─ IntentRecognitionPipeline        │
│ ├─ WorldModel                       │
│ └─ Business logic                   │
└─────────────────────────────────────┘
```

**UI owns**: Lifecycle, wiring, I/O adapters.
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
| Main (Tauri setup)                       | App init, state management              | n/a                                                |
| PTT event loop (async task)              | PTT press/release processing            | TokioMutex<BridgeClient>, RwLock<WorldModel>      |
| Bridge writer (async task)               | WS write exclusion                      | Built into BridgeClient architecture              |
| Audio capture (CPAL callback)            | Mic input, preroll ring buffer          | parking_lot::Mutex<AudioCapture>                  |
| VR overlay thread (Windows)              | VR command dispatch (COM bound)         | broadcast channel input                            |
| Joystick listener (dedicated thread)     | Gamepad button detection (gilrs)        | PttHandler event channel                          |
| Fallback task (async)                    | Agent fallback channel consumer         | mpsc::Sender<FallbackRequest>                      |
| Transcript emitter (async)               | Core transcript → Tauri frontend        | broadcast channel                                  |
| Agent status emitter (async)             | Core agent status → Tauri frontend      | broadcast channel                                  |

## Shutdown Sequence

1. **User triggers app quit** (tray menu or window close)
2. **Tauri shutdown hook** (if configured) calls `coordinate_shutdown()`
3. **Main sends shutdown signal**: `shutdown_tx.send(())`
4. **PTT event loop exits**: channel closes when broadcast sender dropped
5. **CoreRuntime teardown**: Vosk session cleanup, audio capture stop
6. **Process manager cleanup**: Kill agent service subprocess
7. **App exits**

## Performance Considerations

- **PTT latency**: ~100–300ms (capture preroll + grammar swap + network latency to bridge)
- **Audio callback blocking**: Must complete in < 5ms (one 48kHz audio frame)
- **Bridge writer timeout**: 5s per send (prevents deadlock on network hang)
- **Event coalescing**: Reduces redundant bridge operations by 90%+ in stress test

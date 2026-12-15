# UI Desktop Architecture

## Data Flow

The desktop binary delegates startup from [main.rs](main.rs) to the shared
desktop library. During [application setup](desktop_app.rs), the
[Rio client branch](frontend_lifecycle.rs) installs `ClientState` without
constructing `RuntimeWiring` or probing local Core ports. [client.rs](client.rs) preserves the Tauri snapshot and
command surface. The [socket worker](client_transport.rs) connects to a private
Unix socket or an explicit TCP endpoint selected by [client_endpoint.rs](client_endpoint.rs).
See the [remote client guide](../../../docs/ipc/remote-client.md) for trust and
configuration requirements. The worker owns the bounded command writer
and deadlines and calls `native_media.rs` only after matching admission.
On Windows, the [saved device owner](client_device_work.rs) tracks catalog
refreshes, program validation and results, and shortcut preparation. The worker
publishes changes and sends replies in order. Disconnect revokes pending
program launches and retires result channels before the next attachment.
React [subscribes to native state](../../../desktop/src/core/nativeStateObservation.ts)
through `subscribe_native_state` and holds no socket or media authority.
End, mode change and quit signal local media revocation before remote cleanup.
The worker retains bounded shutdown ownership and reports cleanup failures
through recovery state.

During Tauri setup, product Integration uses `IntegrationHost::start` to
pass the Desktop UX and event adapters to the shared lifecycle. The guarded
configuration owner supplies network settings for each attempt. The
compatibility `DesktopApplication::start` entry point takes a caller-resolved
`NetworkConfig`. Both paths schedule runtime acquisition on Tokio and return
the startup outcome to the lifecycle owner.

Tauri flight commands borrow the current ready generation through
`RuntimeState`. Configuration commands use the retained configuration owner
while startup is pending or has failed. Desktop-only preview and window helpers
remain in Tauri. The desktop adapter forwards captured bindings and heartbeat
events from the ready runtime. [Runtime architecture](../../kiki-runtime/architecture.md)
owns the shared wiring stages.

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

The Windows application registers the owned Runtime VR adapter before opening
its forwarding and native startup gates. The adapter keeps the COM-based
overlay on a dedicated thread and owns the phase and payload tasks.
Input services handle sound independently of VR.
Desktop Quit closes the adapter gate and awaits the native join in the same
cleanup operation as audio, speech, and Rio.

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

## Ownership

The [desktop targets](../Cargo.toml) pass their binary names to
[run_desktop](lib.rs). Both explicit roles use [role_main.rs](role_main.rs).
The compatibility binary uses [main.rs](main.rs) and
[selects Integration](bootstrap.rs).

```text
role_main.rs (kiki-frontend, kiki-integration) ─┐
main.rs (kiki-desktop) ────────────────────────┴→ lib.rs

lib.rs → desktop_app.rs
         ├─ Register the Tauri invoke handler
         └─ Set up the selected role
            ├─ frontend_lifecycle.rs → Rio client state
            └─ integration_lifecycle.rs → runtime and platform-specific tray
```

The product library supplies the Tauri context factory to
[run_desktop_with_context](desktop_app.rs) in
[kiki-desktop-app](../../kiki-desktop-app/src/lib.rs).
[desktop_app.rs](desktop_app.rs) owns the desktop command registry.
The [Frontend lifecycle](frontend_lifecycle.rs) installs the Rio client state.
The [Integration lifecycle](integration_lifecycle.rs) starts the application
through [wiring.rs](wiring.rs), manages the preview process and installs the
tray and its icon handler on Windows and Linux. The shared builder registers
the menu handler. Desktop adapters translate runtime events into
Tauri events. The [shared runtime](../../kiki-runtime/architecture.md) owns
runtime construction and service lifetimes.

## Failure modes & observability

- **Runtime startup fails.** [The startup observer](wiring.rs) logs
  `Desktop runtime startup failed` with the error. Configuration commands
  remain available. Flight commands require a ready generation.
- **Integration tray setup fails.** [Integration](integration_lifecycle.rs)
  logs a warning on Windows and tries to show the window with its menu.
  If the window cannot be shown, setup returns the tray error. On Linux,
  Integration shows the main window when the tray is unavailable.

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
| Main thread (Tauri setup)                | Register `DesktopApplication` and Tauri adapters | Tokio runtime enter guard                   |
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
4. Desktop waits up to five seconds on the original runtime Quit request.
   If the bounded wait returns incomplete, Desktop logs the result and can
   continue observing the same request. Desktop exits after both runtime and
   administration retirement are confirmed. An unconfirmed final result keeps
   the app open.
   On Windows, the tray tooltip and window title report pending or failed
   shutdown. On macOS, the main window shows the shutdown status if retirement
   is incomplete or fails. Show still opens the existing window during cleanup.

## Performance Considerations

- **PTT latency**: ~100–300ms (capture preroll + grammar swap + network latency to bridge)
- **Audio callback blocking**: Must complete in < 5ms (one 48kHz audio frame)
- **Bridge writer timeout**: 5s per send (prevents deadlock on network hang)
- **Event coalescing**: Reduces redundant bridge operations by 90%+ in stress test

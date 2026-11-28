# kiki-runtime Architecture

## Data Flow

```text
IntegrationHost::start (guarded configuration owner)
DesktopApplication::start / HeadlessApplication::start (supplied NetworkConfig)
  ↓ (select network settings per attempt, then bind HTTP and Core control listeners)
RuntimeWiring::build (blocking startup worker)
  ├─ Stage BOOTSTRAP
  │   └─ CoreRuntime::start_with_listeners()
  │      ├─ core_runtime
  │      ├─ world_model
  │      ├─ overlay_tx / transcript_tx / rio_status_tx
  │      └─ rio_connected
  ├─ Stage CONTEXT
  │   ├─ resolve workspace root
  │   ├─ locate contracts/intents/
  │   └─ install ActiveTx watch receiver into WorldModel
  ├─ Stage SERVICES
  │   ├─ ProcessManager
  │   ├─ AudioCapture
  │   ├─ AudioMixer + SfxBank
  │   └─ PttHandler
  ├─ Stage SPEECH_PIPELINE
  │   ├─ IntentCatalog + GrammarManager
  │   ├─ RecipientResolver
  │   ├─ RecognitionOrchestrator
  │   └─ SpeechHandle
  ├─ Stage SPEECH_HEALTH
  │   └─ Vosk preflight + bounded health check
  └─ Stage INTEGRATION
      ├─ BridgeClient chunk observer → SpeechHandle (24 kHz fallback path)
      └─ Audio playback sink wiring back into CoreRuntime
  ↓
restore_settings()
  ↓
Acquire owned VR resources (Windows)
  ├─ flight-phase watch channel
  ├─ overlay forwarding task
  └─ earcon projector task
  ↓
start_services()
  ├─ PTT event loop
  ├─ joystick listener and bridge/background tasks
  ├─ world-model / audio / process watchers
  └─ runtime event projection into UX and event-bus sinks
  ↓
Lifecycle owner commits Ready or retires resources
```

## Ownership Boundary

- `kiki-runtime` owns the reusable runtime layer shared by `kiki-desktop` and `kiki-headless`.
- `kiki-core` remains the lower-level execution and state engine; dependency direction stays launcher/headless → runtime → core.
- Tauri-specific UI state and command wiring remain outside this crate.

`runtime/context_task.rs` consumes admitted producer observations into the Core
occurrence reducer under WorldModel's atomic publication boundary. Live composition
shares its full Binding fence with action admission and both final transport writers.
The explicit simulation supplies synthetic session authority only within that
composition. [Core–Rio context](../../docs/ipc/core-rio.md#observed-mission-context)
owns lifecycle semantics and native source limits.

## Key Design Decisions

### 1. Staged startup via `RuntimeWiring`

The application lifecycle runs the same staged construction on initial launch
and explicit restart. Guarded Integration validates configuration and reads its
admitted network settings before listener binding on every attempt. Headless and
compatibility Desktop reuse the supplied `NetworkConfig` on restart. The worker
binds the required endpoints and registers resources
before the owner commits Ready. Critical listener exit and Quit share that
decision. Runtime resources retire outside the decision lock. The
[application lifecycle specification](../../docs/specs/application-roles-and-lifecycle.md#app-04--independent-lifetime)
defines failure and restart behavior.

### 2. Separate audio ingress paths for recognition and fallback

- With `audio-hardware`, `AudioCapture` hands the speech actor its one-shot 16 kHz receiver for recognition.
- `BridgeClient` forwards 24 kHz chunks into `SpeechHandle` for fallback-audio buffering.

That split keeps the local recognizer on the low-latency path without losing full-fidelity audio for fallback dispatch.

### 3. Startup speech health is advisory instead of fatal

The runtime validates the Vosk model path and performs a bounded health probe, but it does not abort the full runtime if the speech backend is unavailable. The desktop and headless callers can still boot and surface a degraded-mode warning.

### 4. Broadcast and watch channels are the integration seam

`overlay_tx`, `transcript_tx`, `rio_status_tx`, and the `ActiveTx` watch channel are the stable way for desktop and headless callers to attach observers without reaching through the runtime into core internals.

## Non-Obvious Constraints

- `start_services()` must be called exactly once because it consumes the stored `ActiveTx` sender.
- Workspace-root discovery walks upward until it finds `rio/`; unusual launch directories fall back to the current directory lineage instead of failing hard.
- With `audio-hardware`, `AudioCapture::take_chunk_receiver_16k()` is a one-time handoff consumed during speech-pipeline construction; an absent receiver remains an invariant failure.
- Without `audio-hardware`, `NullAudioCapture` keeps returning `None`. Wiring supplies a closed, no-frame receiver to the speech actor, whose `Some(samples)` receive branch disables itself on closure. Control, remote audio and explicit shutdown remain available; no microphone stream or synthetic silence is reported as active capture.
- Audio playback sink wiring is feature-gated by `audio-hardware`; non-audio builds keep the same runtime surface but skip the playback callback.
- VR wiring runs in the Windows application composition. Desktop and headless retain the worker and its forwarding tasks through Quit.

### Rio process supervision

The process adapter and its application owner use the same retirement fence
for activation. Quit closes the fence before the host starts cleanup. On Unix,
the supervisor retains an unreaped process-group leader before authorizing
exec. Retiring stop can signal the owned group while the launch operation waits
for the exec result. The supervisor publishes Running only after exec succeeds.
On Windows, process creation assigns Node to the owned job while suspended.
The supervisor creates per-launch, local-only log and status pipes with
current-account access, and checks the connecting PID against the retained
child process before reading. Rio opens the pipes from its managed entry point.
They do not use inherited handles. Development output is forwarded to the host
console, and managed Rio has no interactive console input.
Once cleanup has become uncertain, a retry may observe a Unix process group
but may not signal its numeric ID again because the operating system can reuse it.

## Failure Modes And Observability

- Speech backend unavailable: `startup_speech_error_for_ui()` exposes a user-facing warning while the rest of the runtime continues.
- Agent bridge overload or actor backpressure: audio chunks are dropped with warnings instead of blocking the recognizer path.
- Process, audio, and world-model watchers emit only on change, which keeps the UX/event sinks quieter and makes regressions easier to spot.

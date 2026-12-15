# Speech Module Architecture

## Data Flow

The speech module coordinates the journey from physical PTT press to canonical intent execution. Production PTT uses `SpeechHandle` (in `actor.rs`) which owns the `RecognitionOrchestrator` directly (no mutex, no deadlock).

```text
PTT Press → SpeechHandle.press(radio_ctx)
     ↓
WorldModel.resolve_radio_context() → RadioContext
     ↓
RadioContext.recipient_class() → RecipientClass
     ↓
RecognitionOrchestrator.on_ptt_start() → Create Session (UUID) → Load Grammar JSON
     ↓
CPAL Callback → Drain Thread (48 kHz stereo → mono)
     ├→ 24 kHz path: on_audio_chunk_24k_only(samples)
     │    └→ Store in Ring Buffer (24k, ~10s retention for fallback)
     └→ 16 kHz path: on_audio_chunk_16k_async(samples)
          └→ VAD pre-filter → push_audio() → Vosk worker
                                   ↓
PTT Release → SpeechHandle.release()
     ↓
RecognitionOrchestrator.on_ptt_release() → end_session() → RecognitionResult
     ↓
Outcome? (dispatched in core via PttDispatcher::dispatch from speech::ptt_dispatcher)
     ├→ Intent/Parameter/Structured → CommandParser → StructuredCommand
     │    ↓
     │    RecipientResolver.resolve(token) → RecipientClass
     │    ↓
     │    PttDispatcher::dispatch() → dispatch_tool_request() → ToolRequest → VAICOM Intent Execution
     └→ Unknown/Timeout/Error → send_fallback(audio_24k, FallbackContext) → Rio
```

### Dual-Path Audio Architecture

The audio pipeline uses two independent paths from the drain thread to the speech actor:

1. **24 kHz path** (`audio_rx` channel): Samples are stored in the `AgentAudioBuffer` ring buffer for fallback audio retrieval. This path does not feed recognition.
2. **16 kHz path** (`audio_rx_16k` channel): Pre-resampled samples go through VAD pre-filtering and directly into the Vosk recognizer via `push_audio()`.

Both channels are mandatory. The drain thread resamples from the CPAL device rate (typically 48 kHz) to each target rate independently, avoiding a cascaded resample (48k→24k→16k) that would accumulate filter artifacts.

## Thread Model

The speech module uses a hybrid concurrency model to balance async responsiveness with CPU-intensive recognition:

- **Main Tokio Runtime**: Hosts the `RecognitionOrchestrator`. Handles IPC, PTT events, and coordination.
- **Audio Ingest Worker Thread**: Wrappers should enqueue PCM chunks into the `SpeechHandle` actor via bounded `try_send` instead of calling the orchestrator directly from Tokio tasks.
- **Dedicated Worker Thread**: `VoskInProcess` spawns a dedicated native OS thread for the Vosk model. This prevents heavy speech recognition from blocking the async executor.
- **Communication**: Bounded `mpsc` channels route commands and audio chunks to the worker. `oneshot` channels return session handles and final outcomes.

Current backend control APIs (`start_session`, `swap_grammar`, `partial_result`, `end_session`) use blocking channel operations internally. The `SpeechHandle` actor owns the orchestrator on a dedicated task, avoiding Tokio runtime panics under load.

### Headless retirement

The headless application supplies admission to the speech actor and its native
worker. The actor checks admission before accepting work. Vosk checks before
loading its model, after model construction, and before accepting work or
restarting. A late actor or model releases its owned resources without serving
commands. The actor owns the orchestrator, and the backend joins its native
worker before the actor can finish.

Confirmed shutdown signals the actor and transfers its join to one owned
operation. Every observer sees the same join result. The application Quit
deadline bounds observation, while the join remains owned after an observer
times out or drops. An actor join failure, including one propagated from its
native worker during shutdown, reports incomplete retirement.

## VAD Pre-Filter

Audio chunks arriving from the microphone pass through an energy-based Voice Activity Detection (VAD) pre-filter before reaching Vosk. This prevents silent chunks (microphone self-noise, ambient hiss) from consuming recognition CPU cycles and potentially causing spurious partial matches.

**Placement:** On the 16 kHz path, after `on_audio_chunk_16k_async()` receives samples but before `RecognizerBackend::push_audio()`. The 24 kHz fallback ring buffer receives all audio unconditionally (no VAD gating), so fallback audio is always complete.

**Adaptive threshold:** `VadState` (in `vad.rs`) tracks background noise via an Exponential Moving Average (EMA) of the per-chunk RMS. The speech threshold is `noise_floor × ema_factor` (default 4.0×, minimum 100 RMS). The EMA is only updated during silent chunks so speech energy does not inflate the noise estimate. A hangover timer (default 3 chunks ≈ 60 ms) keeps speech active after the RMS drops below threshold, preventing trailing-consonant clipping. `chunks_since_poll` is not incremented for silent chunks, so partial result polling stays aligned with actual voice activity.

**All-silence short-circuit:** When every 16 kHz chunk in a session was silent (`total_chunks > 0 && total_silent_chunks == total_chunks`), the orchestrator calls `backend.end_session()` and returns `RecognitionResult::Fallback` without invoking the finalizer.

See [audio-pipeline.md](audio-pipeline.md) for threshold derivation, backpressure boundaries, latency instrumentation, and tuning methodology.

## Actor Layer

`SpeechHandle` (in `actor.rs`) is the production PTT entry point. It owns `RecognitionOrchestrator` directly (no `Arc<Mutex<>>`) and runs on a dedicated actor task via `run_actor()`:

- **press(radio_ctx)**: Extracts `RecipientClass` from radio context, builds dynamic session config via `radio_session::build_radio_session_start_config()`, initializes a new orchestrator session. Returns `PttPressOutcome::SessionStarted` or error.
- **24 kHz audio arm** (`audio_rx`): Receives 24 kHz chunks via bounded `try_send`, forwards to `on_audio_chunk_24k_only()` (ring buffer storage only).
- **16 kHz audio arm** (`audio_rx_16k`): Receives pre-resampled 16 kHz chunks, forwards to `on_audio_chunk_16k_async()` (VAD + Vosk recognition). This channel is mandatory.
- **release()**: Finalizes orchestrator session, returns `RecognitionResult`. The caller (UI layer) handles dispatch via speech::ptt_dispatcher::PttDispatcher.

## Session Timeout

The speech actor auto-finalizes any recognition session that exceeds the configurable `session_timeout` duration (default 20 seconds, passed to `SpeechHandle::new`). This prevents stuck sessions when a PTT release event is missed (driver crash, USB disconnect, software bug).

**Mechanism:** The actor maintains a `timeout_deadline: Option<tokio::time::Instant>` set on each successful PTT press. The actor's `select!` loop includes a `sleep_until` arm that fires when the deadline elapses and calls `on_ptt_release_async(true)`. The recognition result is stored in a local `timeout_result` variable and returned on the subsequent PTT release, ensuring no work is silently discarded.

**Race guard:** A `session_active: Arc<AtomicBool>` is shared between the PTT release path and the timeout arm. `swap(false, Ordering::SeqCst)` ensures exactly one of the two concurrent paths proceeds with finalization — the other finds `false` and skips.

**UI notification:** On timeout, the actor clears the partial transcript channel (`partial_tx.send(None)`) and logs a warning. A `session-timeout` Tauri event emission for UI feedback is planned as a follow-up.

See [audio-pipeline.md](audio-pipeline.md) for race-condition analysis and timeout rationale.

## Speech Health Gate

Speech backend health is now an implemented startup and runtime boundary rather
than a design-only follow-up.

- `validate_vosk_prerequisites()` performs fast model-path checks before the
     backend is used.
- `SpeechHandle::health_check()` and backend `health_check()` expose readiness
     through the actor boundary.
- `kiki-runtime/src/wiring.rs` probes backend health during startup and stores
     `startup_speech_error` without failing the rest of the runtime.
- Desktop and headless wrappers surface startup or PTT-time failures through
     overlay and UX feedback paths instead of leaving speech failure silent.

## Observability

Each recognition session produces a `SessionMetrics` record (defined in `metrics.rs`) logged at `info!` level when the session ends.

**Fields captured:**

| Field | Description |
|---|---|
| `session_id` | UUID identifying the session |
| `duration` | Wall-clock duration from session start to end |
| `outcome` | `SessionOutcome` enum: `Dispatched`, `DispatchedWithParameter`, `DispatchedStructured`, `Fallback`, `Error`, `Timeout`, `AllSilence` |
| `total_chunks` | Total 16 kHz chunks received (voiced + silent) |
| `silent_chunks_skipped` | Chunks rejected by the VAD pre-filter |
| `dropped_chunks` | Chunks where `push_audio` returned an error (Vosk backend) |
| `dropped_capture_chunks` | 24 kHz chunks lost at the drain thread `try_send` boundary (from `AudioCapture::dropped_drain_chunks()`) |
| `dropped_16k_capture_chunks` | 16 kHz chunks lost at the drain thread 16 kHz `try_send` boundary (direct device→16 kHz path) |
| `partial_poll_count` | Number of times partial results were polled |
| `grammar_swap_attempted` | Whether a grammar swap to parameter mode was attempted |
| `grammar_swap_succeeded` | Whether the swap succeeded |
| `timed_out` | Whether session ended due to timeout |

**Log format:**
```
INFO [speech::metrics] session=<uuid> duration=<N>ms outcome=<variant> chunks=<N> silent=<N> dropped=<N> capture_drops=<N> capture_drops_16k=<N> polls=<N>
```

Future work: surface metrics as Tauri events for real-time UI display.

## Dispatch Layer

`ptt_dispatcher.rs` provides `PttDispatcher::dispatch()` which is the high-level dispatch orchestrator. It accepts a `RecognitionResult` + `RadioContext`, builds the dispatch payload, handles ambiguous recipients, and calls `dispatch_tool_request()` internally. Returns high-level `DispatchOutcome` enum: `Queued { intent_id }`, `Executed { intent_id }`, `Blocked { intent_id, blocked_reason }`, `AmbiguousRecipient { candidates }`, `NoMatch`, `Error(String)`.

`dispatch.rs` provides the low-level `dispatch_tool_request()` which encapsulates ToolRequest construction and execution via the `IntentExecutor` trait:

- Defines the `IntentExecutor` trait, decoupling the speech pipeline from the concrete `CoreRuntime`
- Constructs `ToolRequest` with `CONTRACT_VERSION` and caller-supplied `context_id: &str`
- Calls `executor.execute()` through the `IntentExecutor` trait abstraction
- Returns `ToolDispatchResult { intent_id, outcome, executed, blocked_reason }`. Use `outcome` to distinguish admission from completion. Only responses without an explicit outcome fall back to `executed`.

This keeps speech-dispatch business logic in `kiki-speech` while UI and runtime layers handle lock acquisition, event routing, and user-facing logging.

## Grammar Lifecycle

Grammars are dynamic and context-sensitive:

1. **Definitions**: `contracts/intents/**/*.json` files define intents and their triggering phrases.
2. **Cataloging**: `IntentCatalog` loads these files into an immutable lookup structure.
3. **Selection**: On PTT press, the `RecipientClass` (e.g., ATC, Tanker) determines which intent set to use.
4. **Generation**: `GrammarManager` converts phrases into a JSON array for Vosk.
5. **Enforcement**: Vosk constrains recognition to the provided grammar, significantly improving accuracy for domain-specific terminology.

Dynamic radio-session composition, recipient-prefix filtering, numbered
callsign normalization, and ambiguity-safe payload assembly are documented in
[radio-session-grammar.md](radio-session-grammar.md).

## Fallback Flow

When local recognition is insufficient, the system leverages cloud-based AI:

1. **Trigger**: `RecognitionOutcome` is `Unknown`, `Timeout`, `Overloaded`, or `Error`.
2. **Buffering**: `AgentAudioBuffer` drains its 24 kHz ring buffer containing the full utterance (all audio is stored unconditionally, independent of VAD).
3. **Context**: `FallbackContext` (defined in `lib.rs`) captures session ID and recipient class for Rio.
4. **Dispatch**: `RioAudioSender` spawns a fire-and-forget task.
5. **Transmission**: `FallbackContext` sent as JSON text frame, then audio as two binary frames (data with `is_final=false`, empty sentinel with `is_final=true`) to Rio via WebSocket. The two-frame protocol aligns with Rio's `onAudio` state machine's setup/teardown contract.
6. **Resolution**: Rio performs cloud recognition and sends a `tool_request` back to the Core's command port.

## Addressing Policy and Structured Command Parsing

Recipient addressing is now owned by the implemented speech stack rather than a
separate proposal document.

- Speakable recipient tokens come from `contracts/intents/_recipient_map.json`
     and `contracts/intents/_grammar_tokens.json`; class keywords stay separate
     from grammar-facing address tokens.
- `GroundCrew` and `Jester` are distinct recipient classes with their own
     routing and addressing behavior.
- `routing_category` is the intent-definition routing hint used by the runtime;
     the legacy `category` naming is no longer the canonical surface.
- `CommandParser`, `RecipientResolver`, and `UniversalResolver` implement the
     universal-mode parsing and resolution flow described below.

When an intent is recognized (especially for parameterized or structured commands), the text is parsed to extract semantic components:

1. **CommandParser** — Syntactic decomposition of raw Vosk output:
   - Extracts **recipient token** (e.g., "magic", "awacs", "tower")
   - Extracts **sender token** (e.g., "springfield 11") — only in non-VSPX mode
   - Extracts **cue word** (e.g., "engage", "attack") for combat-action semantics
   - Extracts **command phrase** — core text matched against intent catalog
   - Extracts **appendices** — slot-introducer phrases (e.g., "from the north", "with mavericks")

2. **RecipientResolver** — Semantic resolution from tokens to RecipientClass:
   - Priority order: exact callsign (texaco → Tanker) → role token (tower → ATC) → class keyword (atc → ATC)
   - Provides `all_tokens()` for parser configuration
   - Primary role: post-recognition token resolution in CommandParser
   - Fallback role: grammar prefix classification when primary context-derived map does not match

3. **Dispatch** — `PttDispatcher::dispatch()` (in `speech/ptt_dispatcher.rs`) constructs the dispatch payload and calls `dispatch_tool_request()` internally to execute via the core runtime.

## Components

**Core Orchestration:**
- `SpeechHandle` / `run_actor()` — Production PTT entry point; owns orchestrator directly on a dedicated actor task
- `RecognitionOrchestrator` — Session lifecycle, audio buffering, and Vosk integration
- `RecognizerBackend` trait + `VoskInProcess` — Speech recognition engine abstraction
- `PttDispatcher` — High-level dispatch orchestrator (in `ptt_dispatcher.rs`): `RecognitionResult` → payload → `dispatch_tool_request()`
- `dispatch_tool_request()` / `IntentExecutor` trait — Low-level ToolRequest construction and dispatch (in `dispatch.rs`); `IntentExecutor` decouples the pipeline from the concrete runtime
- `session_state.rs` — Session lifecycle types extracted from the orchestrator; isolates session state from audio processing logic. Provides `ingest_16k_audio()` for VAD-filtered chunk ingestion into Vosk.
- `UniversalResolver` — Standalone transcript resolution: recipient + intent matching without full PTT pipeline (in `universal_resolver.rs`)

**Audio Processing:**
- `AgentAudioBuffer` — Pure 24 kHz ring buffer (~10 s retention) for fallback audio. 16 kHz audio is received on a separate channel and does not pass through this buffer.
- `Resampler` — 24 kHz → 16 kHz polyphase FIR decimation (3:2 ratio, 18-tap Kaiser-windowed sinc, β=5, ~−40 dB stopband). Retained as a library utility; production resampling now occurs in the drain thread before audio reaches the speech actor. See [audio-pipeline.md](audio-pipeline.md).

**Grammar & Intent Catalog:**
- `GrammarManager` — JSON grammar generation from intent definitions
- `IntentCatalog` — Intent definition loader and lookup
- Context-derived prefix class map — Dynamic callsign → class resolution built from on-frequency recipients

**Structured Parsing:**
- `CommandParser` — Syntactic decomposition (recipient, sender, cue, command phrase, appendices)
- `RecipientResolver` — Semantic token → RecipientClass resolution
- `StructuredCommand` — Parsed output type with extracted fields

**Outcome Types:**
- `PttPressOutcome::SessionStarted { recipient_class, session_id }` — Session successfully started (defined in `lib.rs`)
- `PttPressOutcome::UnmappedCategory { category }` — Radio context category not recognized
- `ptt_dispatcher::DispatchOutcome` enum — High-level dispatch result: `Queued { intent_id }`, `Executed { intent_id }`, `Blocked { intent_id, blocked_reason }`, `AmbiguousRecipient { candidates }`, `NoMatch`, `Error(String)` (defined in `speech::ptt_dispatcher`)
- `ToolDispatchResult { intent_id, outcome, executed, blocked_reason }` — Result of low-level ToolRequest dispatch (defined in `speech::dispatch`)
- `RecognitionResult` enum: `Dispatched { intent_id, raw_transcript, session_id }`, `DispatchedWithParameter { intent_id, parameter, session_id }`, `DispatchedStructured { intent_id, resolved_class, command, session_id }`, `Fallback`, `Error(String)`

## Separability Boundary

The module is designed for backend substitutability via the `RecognizerBackend` trait. This allows swapping the in-process Vosk engine for a remote service or a different library without modifying the orchestrator logic.

## Vosk Library Configuration

The Vosk library path can be customized via the `VOSK_LIB_DIR` environment variable:

- **Default**: `third_party/vosk-win64-0.3.45` (Windows), `third_party/vosk-osx-universal2-0.3.44` (macOS), or system library path (Linux)
- **Custom path**: Set `VOSK_LIB_DIR` to override the default location
- **Windows inputs**: `libvosk.dll`, `libgcc_s_seh-1.dll`, `libstdc++-6.dll`,
  `libwinpthread-1.dll`, and `libvosk.lib` must be materialized regular files
- **Build integration**: `build.rs` watches and validates all five Windows inputs,
  configures the linker, and refreshes the four runtime DLL copies

For the default Windows path, materialize missing or Git LFS pointer inputs with
`git lfs pull` or `scripts/download-vosk.ps1 -Force`. If `VOSK_LIB_DIR` is set,
materialize all five files in that directory or unset the override before using the
default assets. The build script reports the invalid path and does not download
assets itself.

On macOS, `build.rs` watches and validates `libvosk.dylib`, including detection
of unmaterialized LFS pointers. It copies the library into Cargo's `OUT_DIR`,
sets that copy's install name to its absolute path with `install_name_tool`, and
refreshes its ad-hoc signature with `codesign`. The absolute install name reaches
downstream workspace executables through native linking, so tests and development
binaries need no `DYLD_LIBRARY_PATH` or per-consumer linker flags. The original
vendored or custom input is never patched. Xcode Command Line Tools are required.

Rebuild development binaries after relocating or cleaning the Cargo output
directory. The [macOS desktop bundling command](../../desktop/README.md#build-the-macos-app-bundle)
links against a separate staged copy with the install name
`@executable_path/../Frameworks/libvosk.dylib`. Tauri copies that library into
`Contents/Frameworks` and signs it as nested code when signing the app.

Restore the macOS input with `git lfs pull` or the
[macOS download tool](../../docs/tools/vosk-macos-setup.md). The existing model
and audio fixtures are shared across platforms.

## Extension Points

### Adding a New Execution Adapter

The `IntentExecutor` trait (`dispatch.rs`) decouples the speech pipeline
from execution. Currently, `CoreRuntime` is the sole implementor, routing
intents by prefix:

- `COMMS.*` → DCS Lua command via `command_tx`
- `JESTER.*` → Jester keystroke sequence
- `SYS.*` / `CHK.*` → ToolBridge internal handlers

To add a second execution backend (e.g., SRS radio, test harness):

1. **Simple approach:** Implement `IntentExecutor` for your adapter type.
   Change the `Arc<RwLock<dyn IntentExecutor>>` in `PttDispatcher` to
   point to your implementation instead of CoreRuntime.

2. **Multi-adapter approach:** Extract the prefix-routing switch from
   `CoreRuntime::process_tool_request()` into a dispatch table:
   `HashMap<&str, Box<dyn IntentHandler>>`. CoreRuntime becomes a thin
   multiplexer that routes by intent prefix.

The current single-adapter design is intentional — YAGNI until a second
adapter is needed. The trait boundary is the correct extension point.

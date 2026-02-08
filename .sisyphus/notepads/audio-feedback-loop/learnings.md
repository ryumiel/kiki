# Learnings - Audio Feedback Loop

## Conventions & Patterns

### Task 1: Contracts & Types - AudioResponse and Extended Transcript

#### Serde Patterns (Rust)
- **Tag-based serialization**: `#[serde(tag = "type", rename_all = "snake_case")]` creates discriminated unions where the enum variant name becomes a "type" field in JSON
- **Optional field handling**: Use `#[serde(skip_serializing_if = "Option::is_none")]` to omit optional fields from JSON when they're None, keeping payloads lean
- **Field naming**: Rust uses snake_case in struct fields; serde automatically converts to camelCase in JSON via `rename_all` at the enum level

#### JSON Schema Conventions
- **Version field**: Always include a `version` field for contract evolution tracking
- **additionalProperties: false**: Enforces strict schema validation; prevents accidental field additions
- **Required fields**: Clearly mark required vs optional fields; optional fields should have `skip_serializing_if` in Rust

#### TypeScript Discriminated Unions
- **Type safety**: Use discriminated unions (`type: "audio_response"`) for exhaustive pattern matching
- **Optional fields**: Use `?` for optional properties; TypeScript will enforce type narrowing after type checks
- **Naming consistency**: Match Rust snake_case field names in JSON (e.g., `sample_rate`, `is_final`, `trace_id`)

#### Test Patterns
- **Rust**: Use `serde_json::to_string()` and `serde_json::from_str()` for round-trip serialization tests
- **TypeScript**: Use `JSON.stringify()` and `JSON.parse()` with type assertions for envelope tests
- **Coverage**: Test both with and without optional fields to ensure serialization handles all cases

#### Documentation
- **Contract-first**: Link to authoritative JSON schemas in docs; don't restate field definitions
- **Examples**: Provide concrete JSON payloads showing real-world usage of new message types
- **Message type descriptions**: Clearly indicate direction (Agent -> Core vs Core -> Agent) and purpose

#### Key Decisions
1. **AudioResponse as separate message type**: Rather than embedding audio in overlay or tool_response, created a dedicated message type for streaming audio chunks with finality flags
2. **Extended Transcript with speaker/isFinal**: Made these optional to maintain backward compatibility with existing transcript senders
3. **Base64 audio encoding**: Chose base64 over binary to keep WebSocket transport JSON-only, simplifying debugging and cross-platform compatibility

#### Patterns That Worked Well
- TDD approach (RED → GREEN → REFACTOR) caught issues early
- Parallel Rust/TypeScript implementation ensured consistency
- Contract validation script (`npm run validate:contracts`) caught schema issues immediately
- Optional field handling with `skip_serializing_if` kept JSON payloads clean

#### Gotchas Avoided
- **Serde field naming**: Rust struct fields use snake_case; serde's `rename_all` at enum level handles JSON conversion
- **Optional field serialization**: Without `skip_serializing_if`, optional None values would serialize as `null`, bloating payloads
- **TypeScript optional syntax**: Used `?` for optional properties, not `| undefined`, to match JSON schema conventions

### Task 2: Wire xAI Audio and Transcript Forwarding to Core

#### Coordinator Send Patterns
- **Fire-and-forget vs request/response**: `sendToolRequest` uses a pending-map with timeout for request/response flow; `sendAudioResponse` and `sendTranscript` are fire-and-forget (no response expected from Core)
- **Guard pattern**: Both new methods guard with `if (!this.coreSocket || this.coreSocket.readyState !== WebSocket.OPEN) return;` — silently drops if Core disconnected (no buffering per spec)
- **JSON envelope**: Send raw `AgentEnvelope` JSON directly (e.g., `{ type: "audio_response", audio, sampleRate, isFinal }`) — matches the type union in `transport/ws.ts`

#### xAI Realtime API Event Model
- **Audio streaming**: `response.audio.delta` fires for each chunk (base64 PCM16); `response.audio.done` signals end-of-stream
- **Text streaming**: `response.text.delta` provides incremental text; `response.text.done` provides final complete text — these represent Jarvis's spoken words as text
- **Transcript events**: `conversation.item.input_audio_transcription.completed/delta` are for *pilot* speech-to-text (input side)
- **Callback registration**: xai-realtime.ts uses `onXxx(callback)` setter pattern; callbacks are nullable and checked before invocation

#### Callback Wiring in index.ts
- **Pattern**: Register callbacks on `xaiClient` right after construction, before `connect()` — callbacks are ready when events arrive
- **Speaker labeling**: Pilot transcripts come from `onTranscript` (input audio transcription); Jarvis text comes from `onResponseText` (response text generation)
- **Audio sample rate**: Hardcoded 24000 Hz for xAI PCM16 output — matches `output_audio_format: "pcm16"` in session config
- **Final signal**: `onAudioDone` sends empty audio string with `isFinal: true` to signal Core that stream is complete

#### Test Strategy
- **Mock WebSocket injection**: Create coordinator, inject mock WS via `(coordinator as any).coreSocket = mockWs` — avoids actual network connections
- **JSON assertion**: Parse `mockSend.mock.calls[0][0]` to verify envelope structure — more reliable than string matching
- **Negative cases**: Test both null socket and non-OPEN readyState to ensure graceful degradation

### Task 3: Audio Playback (cpal output + ring buffer)

#### cpal output stream pattern
- Use `cpal::default_host()` + `device` selection by name or default, then `device.default_output_config()`.
- Build output stream via `device.build_output_stream(&config, data_cb, err_cb, None)` and call `stream.play()`.
- Store stream to keep it alive; dropping stops playback.

#### Ring buffer usage for audio thread safety
- Use `ringbuf::HeapRb` split into producer/consumer; producer on WS thread, consumer in cpal callback.
- In callback, pop samples into output; fill silence (`0.0`) on underrun to avoid glitches.
- Use a flush flag to drain remaining buffered samples between utterances.

#### Base64 PCM16 decoding gotchas
- Decode base64 into bytes, then parse `i16` via `from_le_bytes` per 2-byte chunk.
- Convert to `f32` with `sample as f32 / 32768.0` to keep range [-1.0, 1.0].

### Task 4: Launcher Audio Output Selector

#### React State & Data Loading
- **Parallel Data Loading**: Used `Promise.all` in `loadData` to fetch settings, input devices, and output devices concurrently.
- **State Mirroring**: Mirrored `AudioDevice` struct from Rust in TypeScript for type safety.
- **Default Selection**: Automatically selected the default output device if one was marked `is_default` in the response.

#### UI Patterns
- **Consistency**: Reused existing `.form-group` and `select` styles for the new output selector to match the input selector perfectly.
- **Event Handling**: Implemented `handleOutputDeviceChange` to update local state immediately and invoke the backend command asynchronously.

#### Playwright Testing
- **Selector Specificity**: Updated generic `locator('select')` to be specific to "Input Device" or "Output Device" sections using `locator('.form-group', { hasText: '...' })`.
- **Environment Setup**: Ensured the Tauri app was running with remote debugging (`--remote-debugging-port=9222`) enabled via `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` environment variable on Windows.

### Task 5: Debug Overlay (Development Dashboard)

#### Playwright Selectors
- When relying on `getByRole('button', { name: '...' })`, ensure the text is exact or use regex.
- When layout changes (e.g. moving controls to a new grid), previous selectors like `.control-btn.start` might match multiple elements if not scoped. Scoping with `.locator('..')` or `filter({ hasText: ... })` is crucial.

#### Tauri & React State
- `useEffect` cleanup functions are essential when setting up event listeners with `listen()`.
- Using functional updates `setState(prev => ...)` is necessary when state depends on previous state (like appending to a log buffer) to avoid stale closures in event handlers.

#### CSS Grid
- `grid-template-areas` provides a very clean way to layout complex dashboards.
- Adjusting container heights (e.g. `calc(100vh - 160px)`) ensures internal scrolling works correctly within grid areas.
## 2026-02-08
- Core runtime now accepts an AudioPlaybackSink trait object to keep UI playback wiring out of core dependencies.
- Tauri AppState mirrors AudioCapture patterns for output playback management.

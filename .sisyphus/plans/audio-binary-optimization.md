# Audio Binary Optimization: Base64/JSON → Raw Binary WebSocket Frames

## TL;DR

> **Quick Summary**: Replace Base64-encoded JSON audio transmission with raw binary WebSocket frames on both internal IPC paths (Agent→Core downlink and Launcher→Agent uplink), eliminating ~33-100% size overhead and CPU-intensive encode/decode operations on every 20ms audio chunk.
> 
> **Deliverables**:
> - Binary frame protocol for audio on Core-Agent WS (port 7200)
> - Binary frame protocol for audio on Launcher-Agent Audio WS (port 8080)
> - Updated `AudioPlaybackSink` trait to accept raw bytes instead of base64 strings
> - Updated contracts and IPC documentation
> - Full TDD test coverage for binary framing on both Rust and TypeScript sides
> 
> **Estimated Effort**: Medium
> **Parallel Execution**: YES — 2 waves
> **Critical Path**: Task 1 → Task 2 → Task 3 → Task 4 → Task 5 → Task 7

---

## Context

### Original Request
Current implementation uses Base64 for audio transmission which is a performance overhead. Optimize it using binary format.

### Interview Summary
**Key Discussions**:
- Both audio paths should be optimized (uplink and downlink)
- Clean break — no backward compatibility needed
- Binary framing: fixed header + raw PCM16 bytes payload
- Non-audio messages stay JSON text frames
- TDD approach agreed

**Research Findings**:
- **Path B (Downlink, Agent→Core, port 7200)**: xAI returns base64 audio → agent wraps in JSON `{ type: "audio_response", audio: "<base64>", ... }` → Core decodes base64 → PCM16 → f32. **33% size inflation + base64 decode CPU on every 20ms chunk.**
- **Path A (Uplink, Launcher→Agent, port 8080)**: Launcher sends `AudioMessage` as JSON with `audio_chunk: Vec<i16>` (number array). Each 2-byte i16 becomes ~4 bytes of JSON text. **~2x size inflation + JSON parse cost.** Agent then re-encodes to base64 for xAI anyway.
- xAI Realtime API natively uses base64 — this boundary cannot change.
- `runtime.rs:700` has a `_ => {}` catch-all that **silently drops** `Message::Binary` frames — most dangerous failure mode during development.
- `AudioPlaybackSink` trait has `write_samples(&self, pcm16_base64: &str)` — propagates to 3 files.
- `response_tx` channel in `runtime.rs:585` is typed `mpsc::channel::<String>(32)` — only sends text. Out of scope since Core only *receives* audio.
- `AudioMessage.context` field is always `None` — dead weight in current JSON, can be omitted from binary format.

### Metis Review
**Identified Gaps** (addressed):
- `ptt_channel` metadata in Path A is variable-length JSON — doesn't fit in fixed binary header. **Resolution**: First message per PTT press sends JSON with `ptt_channel` context, subsequent messages are pure binary audio frames. The `is_last=true` sentinel is a binary frame (no metadata needed, just the flag).
- `trace_id` in Path B is optional variable-length string — can't go in fixed binary header. **Resolution**: Drop `trace_id` from binary audio frames. It was used only for error logging and can be correlated at session level.
- `timestamp_ms` in Path A — agent never uses it beyond validation. **Resolution**: Drop from binary frames.
- `sample_rate` is always 24000 on both paths. **Resolution**: Include in binary header for protocol correctness (4 bytes per frame, negligible vs payload). Receiver can assert expected value.
- Silent data loss risk from `runtime.rs:700` catch-all. **Resolution**: Task 1 adds `Message::Binary` handling FIRST, before any sender changes.
- Endianness: PCM16 is little-endian throughout. **Resolution**: Documented explicitly in protocol spec.

---

## Work Objectives

### Core Objective
Eliminate Base64 and JSON encoding overhead from all internal audio transmission paths by switching to raw binary WebSocket frames with a compact fixed-size header.

### Concrete Deliverables
- Binary audio frame parser/serializer in Rust (`src/adapters/transport/ws.rs`)
- Binary audio frame parser/serializer in TypeScript (`agent-service/src/transport/`)
- Updated `runtime.rs` WS server to handle `Message::Binary` for audio
- Updated `coordinator.ts` to send binary frames for audio_response
- Updated `stream.rs` to send raw binary PCM16 (not JSON)
- Updated `audio-ws.ts` to receive raw binary PCM16
- Updated `AudioPlaybackSink` trait signature: `&str` → `&[u8]`
- Updated `playback.rs` to accept raw bytes (no base64 decode)
- Updated `contracts/audio-response.schema.json` (deprecated, note binary format)
- Updated `docs/ipc/core-agent.md` with binary frame specification
- Updated `docs/ipc/launcher-agent-audio.md` with binary frame specification

### Definition of Done
- [ ] `cargo test --workspace` passes with 0 failures
- [ ] `npm test` in `agent-service/` passes with 0 failures
- [ ] Zero base64 encode/decode in the audio hot path (only at xAI boundary in `index.ts`)
- [ ] Non-audio messages (tool_request, tool_response, transcript, overlay, agent_status, health) still work as JSON text frames

### Must Have
- Raw binary PCM16 transmission on both paths
- Fixed-size binary header with type, sample_rate, and flags
- TDD: failing tests written before implementation
- Explicit little-endian byte order in protocol and code

### Must NOT Have (Guardrails)
- **MUST NOT** touch `xai-realtime.ts` or its base64 send/receive — xAI API boundary stays as-is
- **MUST NOT** change non-audio message types — `tool_request`, `tool_response`, `transcript`, `health`, `overlay`, `agent_status` remain JSON text frames
- **MUST NOT** add compression, encryption, or codec support (Opus, etc.) — raw PCM16 only
- **MUST NOT** modify `transport/ws.ts` (agent WS server on port 7210) — not in scope
- **MUST NOT** change the `response_tx` channel type in `runtime.rs` — Core only receives audio, doesn't send it
- **MUST NOT** add variable-length fields to the binary header (no strings)
- **MUST NOT** add AI-slop like excessive error types, retry logic, or abstraction layers — keep it minimal

---

## Verification Strategy (MANDATORY)

> **UNIVERSAL RULE: ZERO HUMAN INTERVENTION**
>
> ALL tasks in this plan MUST be verifiable WITHOUT any human action.
> No "manually test audio", no "user verifies playback works".
> ALL verification is executed by the agent using tools.

### Test Decision
- **Infrastructure exists**: YES
- **Automated tests**: TDD (RED-GREEN-REFACTOR)
- **Framework**: Rust `#[test]` + `serde_json` assertions; `npm test` (bun) for agent-service

### TDD Structure

Each TODO follows RED-GREEN-REFACTOR:

1. **RED**: Write failing test first
   - Test file exists, implementation doesn't match yet
   - Command: `cargo test --workspace` or `npm test`
   - Expected: FAIL
2. **GREEN**: Implement minimum code to pass
   - Command: same
   - Expected: PASS
3. **REFACTOR**: Clean up while keeping green
   - Command: same
   - Expected: PASS (still)

---

## Binary Frame Protocol Specification

### Path B: Audio Response (Agent → Core, port 7200)

Audio frames use `Message::Binary` WebSocket frames. Non-audio messages continue using `Message::Text` JSON frames.

```
Offset  Size   Field         Description
──────  ────   ─────         ───────────
0       1      msg_type      0x01 = audio_data
1       4      sample_rate   u32 LE (always 24000 today)
5       1      flags         bit 0 = is_final
6       N      payload       Raw PCM16 LE bytes (N = frame_len - 6)
```

- **Total header**: 6 bytes fixed
- **Payload**: Raw PCM16 little-endian bytes. 0 bytes is valid when `is_final=true`.
- **Endianness**: All multi-byte fields are **little-endian**.
- **`trace_id`**: Not included in binary frames. Session-level correlation is sufficient.

### Path A: Audio Capture (Launcher → Agent, port 8080)

**First message per PTT press**: `Message::Text` JSON with channel context:
```json
{
  "type": "ptt_start",
  "ptt_channel": { ... },
  "audio_chunk": "<binary follows in next frame>"
}
```

**Subsequent messages (including first audio)**: `Message::Binary` with same header:
```
Offset  Size   Field         Description
──────  ────   ─────         ───────────
0       1      msg_type      0x02 = audio_capture
1       4      sample_rate   u32 LE (always 24000)
5       1      flags         bit 0 = is_last
6       N      payload       Raw PCM16 LE bytes
```

- **`ptt_channel`**: Sent only in the initial JSON `ptt_start` message. Not repeated per chunk.
- **`context`**: Omitted entirely (always `None` in current code).
- **`timestamp_ms`**: Omitted (unused by agent).
- **Preroll audio**: Sent as the first binary frame immediately after `ptt_start`.

### Message Type Registry

| msg_type | Name           | Direction       | Description |
|----------|----------------|-----------------|-------------|
| 0x01     | audio_data     | Agent → Core    | TTS playback audio |
| 0x02     | audio_capture  | Launcher → Agent| Mic capture audio |

---

## Execution Strategy

### Parallel Execution Waves

```
Wave 1 (Start Immediately):
├── Task 1: Define binary protocol module + tests (Rust + TS)
└── (sequential within wave)

Wave 2 (After Task 1):
├── Task 2: Path B receiver — runtime.rs Binary handling + AudioPlaybackSink
├── Task 3: Path B sender — coordinator.ts binary audio frames
│   (Task 2 and 3 can be parallel IF on different agents)
└── Task 4: Path A sender — stream.rs binary frames (depends on Task 1 only)

Wave 3 (After Wave 2):
├── Task 5: Path A receiver — audio-ws.ts + index.ts binary handling
└── Task 6: Integration tests — both paths end-to-end (depends on 2-5)

Wave 4 (After Wave 3):
└── Task 7: Update contracts, docs, and cleanup

Critical Path: Task 1 → Task 2 → Task 3 → Task 6 → Task 7
Parallel Speedup: ~30% faster than pure sequential
```

### Dependency Matrix

| Task | Depends On | Blocks | Can Parallelize With |
|------|------------|--------|---------------------|
| 1 | None | 2, 3, 4, 5 | None (foundation) |
| 2 | 1 | 3, 6 | 4 |
| 3 | 1, 2 | 6 | 4, 5 |
| 4 | 1 | 5, 6 | 2, 3 |
| 5 | 1, 4 | 6 | 3 |
| 6 | 2, 3, 4, 5 | 7 | None |
| 7 | 6 | None | None (final) |

### Agent Dispatch Summary

| Wave | Tasks | Recommended Agents |
|------|-------|-------------------|
| 1 | 1 | `task(category="unspecified-high", load_skills=[], ...)` |
| 2 | 2, 3, 4 | `task(category="unspecified-high", load_skills=[], ...)` (2+4 parallel, 3 after 2) |
| 3 | 5, 6 | `task(category="unspecified-high", load_skills=[], ...)` |
| 4 | 7 | `task(category="writing", load_skills=[], ...)` |

---

## TODOs

- [x] 1. Define binary audio frame protocol module with TDD (Rust + TypeScript)

  **What to do**:

  **RED** — Write failing tests first:
  - Rust: Create tests in `src/adapters/transport/ws.rs` (or a new `binary_audio.rs` module):
    - `test_encode_audio_data_frame`: Encode known PCM16 samples `[0x00, 0x80, 0xFF, 0x7F]` (i16 values -32768 and 32767) into binary frame, assert header bytes match spec (0x01, sample_rate LE, flags), assert payload is raw bytes.
    - `test_decode_audio_data_frame`: Parse a hand-crafted binary buffer back into struct, assert sample_rate=24000, is_final=false, payload matches.
    - `test_decode_audio_data_final_empty`: Parse binary frame with is_final=true and 0-byte payload — must not error.
    - `test_decode_invalid_header_too_short`: Buffer < 6 bytes → error.
    - `test_encode_audio_capture_frame`: Same as above but with msg_type=0x02.
  - TypeScript: Create `agent-service/src/transport/binary-audio.test.ts`:
    - `encodes audio_data frame correctly`: Build binary frame from known PCM16 Buffer, assert header bytes.
    - `decodes audio_data frame correctly`: Parse binary buffer, assert sample_rate, is_final, payload.
    - `handles is_final with empty payload`: Parse final frame with 0-byte payload.
    - `rejects too-short buffer`: Buffer < 6 bytes → throw/null.
  - Run tests: `cargo test --workspace` → FAIL, `npm test` → FAIL

  **GREEN** — Implement the protocol module:
  - Rust: Create `src/adapters/transport/binary_audio.rs` with:
    - `pub struct BinaryAudioFrame { pub msg_type: u8, pub sample_rate: u32, pub is_final: bool, pub payload: Vec<u8> }`
    - `pub fn encode(frame: &BinaryAudioFrame) -> Vec<u8>` — writes 6-byte header + payload
    - `pub fn decode(data: &[u8]) -> Result<BinaryAudioFrame, BinaryAudioError>` — parses header + payload
    - `pub const MSG_TYPE_AUDIO_DATA: u8 = 0x01;`
    - `pub const MSG_TYPE_AUDIO_CAPTURE: u8 = 0x02;`
    - Add `pub mod binary_audio;` to `src/adapters/transport/mod.rs`
  - TypeScript: Create `agent-service/src/transport/binary-audio.ts` with:
    - `encodeBinaryAudioFrame(msgType, sampleRate, isFinal, pcm16Buffer) → Buffer`
    - `decodeBinaryAudioFrame(buffer) → { msgType, sampleRate, isFinal, payload: Buffer }`
    - `MSG_TYPE_AUDIO_DATA = 0x01`, `MSG_TYPE_AUDIO_CAPTURE = 0x02`
  - Run tests: `cargo test --workspace` → PASS, `npm test` → PASS

  **REFACTOR** — Clean up:
  - Ensure error types are descriptive
  - Add doc comments on public API
  - Run tests again → PASS

  **Must NOT do**:
  - Do not add variable-length string fields to the binary format
  - Do not add compression or encoding beyond raw bytes
  - Do not touch any existing files except adding `mod binary_audio` to transport/mod.rs

  **Recommended Agent Profile**:
  - **Category**: `unspecified-high`
    - Reason: Cross-language protocol implementation (Rust + TS) requiring precise byte-level correctness
  - **Skills**: `[]`
    - No special skills needed — standard file editing and test running
  - **Skills Evaluated but Omitted**:
    - `playwright`: No browser interaction needed
    - `frontend-ui-ux`: No UI work

  **Parallelization**:
  - **Can Run In Parallel**: NO
  - **Parallel Group**: Wave 1 (solo)
  - **Blocks**: Tasks 2, 3, 4, 5
  - **Blocked By**: None (can start immediately)

  **References**:

  **Pattern References**:
  - `src/adapters/transport/ws.rs:15-55` — Existing `AgentEnvelope` serde tagged enum — shows the current message structure pattern
  - `src/adapters/transport/ws.rs:262-293` — `test_audio_response_serialization` — test style to follow for new binary tests
  - `src/ui-desktop/audio/playback.rs:131-134` — `i16::from_le_bytes` pattern — confirms little-endian PCM16 handling

  **API/Type References**:
  - `src/adapters/transport/mod.rs` — Module registration file where `pub mod binary_audio` must be added

  **Test References**:
  - `src/adapters/transport/ws.rs:262-498` — Comprehensive test suite showing Rust test patterns for this module
  - `agent-service/tests/e2e/audio-pipeline.test.ts:27-41` — Shows PCM16 buffer construction in TypeScript tests

  **Documentation References**:
  - Binary Frame Protocol Specification section above — authoritative spec for header layout

  **WHY Each Reference Matters**:
  - `ws.rs` tests show exact assertion style (serde roundtrip) — new binary tests should follow same pattern
  - `playback.rs` LE bytes confirm endianness assumption — new encoder must match
  - `audio-pipeline.test.ts` shows how TS tests construct PCM16 buffers — reuse that pattern

  **Acceptance Criteria**:

  - [ ] `src/adapters/transport/binary_audio.rs` exists with encode/decode functions
  - [ ] `agent-service/src/transport/binary-audio.ts` exists with encode/decode functions
  - [ ] `cargo test --workspace` → PASS (includes 5+ new binary frame tests)
  - [ ] `npm test` in `agent-service/` → PASS (includes 4+ new binary frame tests)
  - [ ] Byte-level verification: encode `[i16::MIN, i16::MAX]` → decode → get exact same values

  **Agent-Executed QA Scenarios**:

  ```
  Scenario: Rust binary frame encode/decode roundtrip
    Tool: Bash
    Preconditions: Rust toolchain installed
    Steps:
      1. cargo test --workspace -- binary_audio 2>&1
      2. Assert: output contains "test result: ok"
      3. Assert: output contains at least 5 "test ... ok" lines
      4. Assert: 0 failures
    Expected Result: All binary frame tests pass
    Evidence: Terminal output captured

  Scenario: TypeScript binary frame encode/decode roundtrip
    Tool: Bash
    Preconditions: npm dependencies installed in agent-service/
    Steps:
      1. cd agent-service && npm test -- binary-audio 2>&1
      2. Assert: output contains pass indicators
      3. Assert: 0 failures
    Expected Result: All binary frame tests pass
    Evidence: Terminal output captured
  ```

  **Commit**: YES
  - Message: `feat(transport): add binary audio frame protocol module (Rust + TS)`
  - Files: `src/adapters/transport/binary_audio.rs`, `src/adapters/transport/mod.rs`, `agent-service/src/transport/binary-audio.ts`, `agent-service/src/transport/binary-audio.test.ts`
  - Pre-commit: `cargo test --workspace && cd agent-service && npm test`

---

- [x] 2. Path B Receiver: Update Core WS server + AudioPlaybackSink to accept binary audio (TDD)

  **What to do**:

  **RED** — Write failing tests first:
  - Rust: Add tests in `src/adapters/transport/ws.rs`:
    - `test_read_binary_audio_frame`: Simulate a `Message::Binary` containing a valid audio_data frame, assert it parses into the correct struct.
  - Rust: Update existing `test_audio_response_serialization` to verify old JSON format is no longer needed (or mark it as `#[ignore]` with comment).
  - Rust: Add test in `src/ui-desktop/audio/playback.rs`:
    - `test_write_samples_raw_bytes`: Call `write_samples` with raw `&[u8]` PCM16 bytes (not base64), verify buffer contains correct f32 samples.
    - `test_write_samples_empty_bytes`: Call with empty slice → no error, no samples added.
  - Run: `cargo test --workspace` → FAIL (signature mismatch)

  **GREEN** — Implement:
  1. Change `AudioPlaybackSink` trait in `src/runtime.rs:42`:
     - `fn write_samples(&self, pcm16_base64: &str)` → `fn write_samples(&self, pcm16_bytes: &[u8])`
  2. Update `PlaybackHandle` in `src/ui-desktop/main.rs:40`:
     - `fn write_samples(&self, pcm16_bytes: &[u8])` → delegates to `playback.write_samples(pcm16_bytes)`
  3. Update `AudioPlayback::write_samples` in `src/ui-desktop/audio/playback.rs:121`:
     - Remove `pcm16_base64: &str` parameter, replace with `pcm16_bytes: &[u8]`
     - Remove `let bytes = STANDARD.decode(pcm16_base64)?;` — accept bytes directly
     - Remove `use base64::engine::general_purpose::STANDARD; use base64::Engine;` imports if no longer needed
  4. Update `runtime.rs:609` WS read loop to handle `Message::Binary`:
     - Add `Some(Ok(Message::Binary(data))) =>` arm BEFORE the `_ => {}` catch-all
     - Use `binary_audio::decode(&data)` to parse the frame
     - If `msg_type == MSG_TYPE_AUDIO_DATA`: extract payload bytes, call `playback.write_samples(&frame.payload)`
     - Handle `is_final` → call `playback.finish()`
     - Log warning for unknown msg_type
  5. Run: `cargo test --workspace` → PASS

  **REFACTOR** — Remove dead code:
  - Remove `base64` crate dependency from `Cargo.toml` if no other module uses it (check first!)
  - Remove `AgentEnvelope::AudioResponse` variant from the enum if no longer needed (the JSON audio path is dead)
  - Run: `cargo test --workspace` → PASS

  **Must NOT do**:
  - Do not change `response_tx` channel type — Core doesn't send audio
  - Do not modify non-audio message handling
  - Do not remove `AgentEnvelope::AudioResponse` if other tests still reference it — mark deprecated instead

  **Recommended Agent Profile**:
  - **Category**: `unspecified-high`
    - Reason: Trait signature change propagating across 3 files + WS server modification — requires careful coordination
  - **Skills**: `[]`
  - **Skills Evaluated but Omitted**:
    - `playwright`: No browser work
    - `frontend-ui-ux`: No UI work

  **Parallelization**:
  - **Can Run In Parallel**: YES (with Task 4)
  - **Parallel Group**: Wave 2 (with Task 4)
  - **Blocks**: Tasks 3, 6
  - **Blocked By**: Task 1

  **References**:

  **Pattern References**:
  - `src/runtime.rs:636-661` — Current `AudioResponse` handling in WS read loop — this is the code being replaced with binary handling
  - `src/runtime.rs:609-700` — Full WS message dispatch — shows the `Message::Text` match arm pattern to follow for `Message::Binary`
  - `src/runtime.rs:41-45` — `AudioPlaybackSink` trait definition — the signature being changed

  **API/Type References**:
  - `src/ui-desktop/main.rs:39-53` — `PlaybackHandle` impl of `AudioPlaybackSink` — must update signature here too
  - `src/ui-desktop/audio/playback.rs:121-169` — `AudioPlayback::write_samples` — the actual implementation that does base64 decode → PCM16 → f32

  **Test References**:
  - `src/adapters/transport/ws.rs:267-293` — `test_audio_response_serialization` — existing test to update/deprecate
  - `src/adapters/transport/ws.rs:411-433` — `test_audio_response_from_ts_json` — existing JSON audio test to update/deprecate

  **External References**:
  - Task 1 output: `src/adapters/transport/binary_audio.rs` — the `decode()` function to use

  **WHY Each Reference Matters**:
  - `runtime.rs:636-661` is the EXACT code being modified — executor must understand current audio handling before changing it
  - `runtime.rs:700` `_ => {}` is the silent-drop catch-all that currently eats binary frames — the new `Message::Binary` arm goes before this
  - `playback.rs:121-169` is where base64 decode happens — executor removes the decode, keeps the PCM16→f32 conversion

  **Acceptance Criteria**:

  - [ ] `AudioPlaybackSink::write_samples` signature is `(&self, pcm16_bytes: &[u8])` in `runtime.rs`
  - [ ] `PlaybackHandle::write_samples` accepts `&[u8]` in `main.rs`
  - [ ] `AudioPlayback::write_samples` accepts `&[u8]` in `playback.rs` — no base64 decode
  - [ ] `runtime.rs` WS read loop has `Message::Binary` arm that parses binary audio frames
  - [ ] `cargo test --workspace` → PASS (0 failures)

  **Agent-Executed QA Scenarios**:

  ```
  Scenario: Rust compilation succeeds with new trait signature
    Tool: Bash
    Preconditions: Task 1 complete
    Steps:
      1. cargo build --workspace 2>&1
      2. Assert: "Finished" in output, no errors
    Expected Result: Clean build with updated trait signature
    Evidence: Terminal output captured

  Scenario: All Rust tests pass including new binary receiver tests
    Tool: Bash
    Preconditions: Implementation complete
    Steps:
      1. cargo test --workspace 2>&1
      2. Assert: "test result: ok" in output
      3. Assert: 0 failures
      4. Assert: output contains "test_write_samples_raw_bytes ... ok"
    Expected Result: All tests pass
    Evidence: Terminal output captured

  Scenario: Old JSON audio response tests updated or removed
    Tool: Bash
    Preconditions: Implementation complete
    Steps:
      1. cargo test --workspace -- test_audio_response 2>&1
      2. Assert: no test failures (tests either updated, ignored, or removed)
    Expected Result: No stale test failures
    Evidence: Terminal output captured
  ```

  **Commit**: YES
  - Message: `feat(core): accept binary audio frames in WS server, update AudioPlaybackSink to raw bytes`
  - Files: `src/runtime.rs`, `src/ui-desktop/main.rs`, `src/ui-desktop/audio/playback.rs`, `src/adapters/transport/ws.rs`
  - Pre-commit: `cargo test --workspace`

---

- [x] 3. Path B Sender: Update agent-service coordinator to send binary audio frames (TDD)

  **What to do**:

  **RED** — Write failing tests first:
  - TypeScript: Add/update tests in `agent-service/src/agent/coordinator.test.ts` (create if doesn't exist):
    - `sendAudioResponse sends binary frame instead of JSON`: Mock WebSocket, call `sendAudioResponse(base64Audio, 24000, false)`, assert `ws.send` was called with a `Buffer` (not a string), assert first byte is `0x01`, assert sample_rate bytes are correct LE.
    - `sendAudioResponse with isFinal sends is_final flag`: Assert flags byte has bit 0 set.
    - `sendAudioResponse with empty audio on final`: Assert valid binary frame with 0-byte payload.
  - Run: `npm test` → FAIL

  **GREEN** — Implement:
  1. Import `encodeBinaryAudioFrame, MSG_TYPE_AUDIO_DATA` from `../transport/binary-audio` in `coordinator.ts`
  2. Modify `sendAudioResponse(audio: string, sampleRate: number, isFinal: boolean)` in `coordinator.ts:150-162`:
     - Convert base64 `audio` string to raw bytes: `const pcm16Bytes = audio ? Buffer.from(audio, "base64") : Buffer.alloc(0);`
     - Encode binary frame: `const frame = encodeBinaryAudioFrame(MSG_TYPE_AUDIO_DATA, sampleRate, isFinal, pcm16Bytes);`
     - Send as binary: `this.coreSocket.send(frame);` (ws library sends Buffer as binary frame automatically)
     - Remove `JSON.stringify` wrapping for audio
  3. Run: `npm test` → PASS

  **REFACTOR** — Clean up:
  - Ensure `sendAudioResponse` signature stays the same (still accepts base64 string from xAI boundary in `index.ts`)
  - The base64→bytes conversion now happens HERE instead of in Core's playback.rs
  - Run: `npm test` → PASS

  **Must NOT do**:
  - Do not change the `sendAudioResponse` method signature — `index.ts` still passes base64 from xAI
  - Do not modify `sendToolRequest`, `sendTranscript`, `sendAgentStatus` — they stay JSON
  - Do not touch `xai-realtime.ts`

  **Recommended Agent Profile**:
  - **Category**: `unspecified-high`
    - Reason: WebSocket binary frame sending with precise byte-level encoding
  - **Skills**: `[]`
  - **Skills Evaluated but Omitted**:
    - `playwright`: No browser work

  **Parallelization**:
  - **Can Run In Parallel**: NO (depends on Task 2 for Core receiver to be ready)
  - **Parallel Group**: Wave 2 (after Task 2, can parallel with Task 5)
  - **Blocks**: Task 6
  - **Blocked By**: Tasks 1, 2

  **References**:

  **Pattern References**:
  - `agent-service/src/agent/coordinator.ts:150-162` — Current `sendAudioResponse` — the exact method being modified
  - `agent-service/src/agent/coordinator.ts:139-144` — `sendToolRequest` using `JSON.stringify` — shows the JSON pattern that audio MUST DEPART FROM (but tool_request stays JSON)

  **API/Type References**:
  - Task 1 output: `agent-service/src/transport/binary-audio.ts` — `encodeBinaryAudioFrame()` function to import and use
  - `agent-service/src/index.ts:31-38` — `client.onAudio` callback — shows how `sendAudioResponse` is called with base64 from xAI

  **Test References**:
  - `agent-service/tests/e2e/audio-pipeline.test.ts` — Existing E2E test that may need updating if it asserts JSON audio format

  **WHY Each Reference Matters**:
  - `coordinator.ts:150-162` is the EXACT code being changed — executor must see current JSON.stringify pattern
  - `index.ts:31-38` shows the caller — proves `audio` parameter is base64 string from xAI, so signature stays same
  - `audio-pipeline.test.ts` may assert JSON audio format and would break — executor must check

  **Acceptance Criteria**:

  - [ ] `coordinator.sendAudioResponse` sends `Buffer` (binary WS frame), not JSON string
  - [ ] Binary frame header: byte 0 = 0x01, bytes 1-4 = 24000 LE, byte 5 = flags
  - [ ] `sendToolRequest`, `sendTranscript`, `sendAgentStatus` still send JSON text
  - [ ] `npm test` in `agent-service/` → PASS (0 failures)

  **Agent-Executed QA Scenarios**:

  ```
  Scenario: Agent-service tests pass with binary audio sending
    Tool: Bash
    Preconditions: Tasks 1-2 complete
    Steps:
      1. cd agent-service && npm test 2>&1
      2. Assert: all tests pass, 0 failures
      3. Assert: coordinator binary audio tests present and passing
    Expected Result: All tests pass including new binary frame tests
    Evidence: Terminal output captured

  Scenario: Non-audio messages still work as JSON
    Tool: Bash
    Preconditions: Implementation complete
    Steps:
      1. cd agent-service && npm test -- coordinator 2>&1
      2. Assert: tool request tests pass (JSON format preserved)
      3. Assert: transcript tests pass (JSON format preserved)
    Expected Result: Non-audio JSON messages unaffected
    Evidence: Terminal output captured
  ```

  **Commit**: YES (groups with Task 2)
  - Message: `feat(agent): send binary audio frames to core instead of JSON/base64`
  - Files: `agent-service/src/agent/coordinator.ts`, `agent-service/src/agent/coordinator.test.ts`
  - Pre-commit: `cd agent-service && npm test`

---

- [x] 4. Path A Sender: Update Launcher stream.rs to send binary audio frames (TDD)

  **What to do**:

  **RED** — Write failing tests first:
  - Rust: Add tests in `src/ui-desktop/bridge/stream.rs`:
    - `test_ptt_start_message_is_json`: Verify that the first message on PTT press is a JSON text frame containing `{ "type": "ptt_start", "ptt_channel": {...} }`.
    - `test_audio_chunks_are_binary_frames`: Verify subsequent audio chunks are `Message::Binary` with correct binary header (0x02, sample_rate, flags).
    - `test_ptt_release_sends_binary_final`: Verify the last message has `is_last=true` in the binary flags byte.
  - Run: `cargo test --workspace` → FAIL

  **GREEN** — Implement:
  1. Import `binary_audio::{encode, BinaryAudioFrame, MSG_TYPE_AUDIO_CAPTURE}` in `stream.rs`
  2. Add a `PttStartMessage` struct for the initial JSON message:
     ```rust
     #[derive(Serialize)]
     struct PttStartMessage {
         #[serde(rename = "type")]
         msg_type: String, // "ptt_start"
         ptt_channel: Option<PttChannelContext>,
     }
     ```
  3. Modify `start_audio_streaming`:
     - First message: Send `Message::Text(serde_json::to_string(&PttStartMessage {...}))` with ptt_channel context
     - Immediately after: Send preroll audio as `Message::Binary(encode(&BinaryAudioFrame { msg_type: 0x02, sample_rate: 24000, is_final: false, payload: pcm16_to_bytes(preroll) })))`
  4. Modify the spawned streaming loop:
     - Each chunk: `Message::Binary(encode(&BinaryAudioFrame { ... }))`
     - Convert `Vec<i16>` to `Vec<u8>` (raw LE bytes): `audio_chunk.iter().flat_map(|s| s.to_le_bytes()).collect()`
  5. Modify `stop_audio_streaming`:
     - Final message: `Message::Binary` with `is_final=true` + remaining samples as payload
  6. Remove `AudioMessage` struct and its serde derives (no longer needed)
  7. Run: `cargo test --workspace` → PASS

  **REFACTOR** — Clean up:
  - Remove unused `serde::Deserialize` import if `AudioMessage` was the only deserializable struct
  - Keep tests for `AudioMessage` backward compat? No — clean break.
  - Run: `cargo test --workspace` → PASS

  **Must NOT do**:
  - Do not send `ptt_channel` in every binary frame — only in the initial JSON `ptt_start`
  - Do not include `context` or `timestamp_ms` in any frame
  - Do not modify audio capture logic — only the serialization/sending

  **Recommended Agent Profile**:
  - **Category**: `unspecified-high`
    - Reason: WebSocket binary sending with protocol framing, async Rust
  - **Skills**: `[]`
  - **Skills Evaluated but Omitted**:
    - `playwright`: No browser work

  **Parallelization**:
  - **Can Run In Parallel**: YES (with Tasks 2, 3)
  - **Parallel Group**: Wave 2
  - **Blocks**: Tasks 5, 6
  - **Blocked By**: Task 1

  **References**:

  **Pattern References**:
  - `src/ui-desktop/bridge/stream.rs:50-119` — `start_audio_streaming` — the exact method being modified (preroll + streaming loop)
  - `src/ui-desktop/bridge/stream.rs:122-149` — `stop_audio_streaming` — PTT release handler being modified
  - `src/ui-desktop/bridge/stream.rs:14-22` — `AudioMessage` struct — being replaced/removed

  **API/Type References**:
  - Task 1 output: `src/adapters/transport/binary_audio.rs` — `encode()`, `BinaryAudioFrame`, `MSG_TYPE_AUDIO_CAPTURE`
  - `src/ui-desktop/bridge/stream.rs:76-79` — Current `serde_json::to_vec` + `Message::Binary` pattern — being replaced with `binary_audio::encode` + `Message::Binary`

  **Test References**:
  - `src/ui-desktop/bridge/stream.rs:153-222` — Existing `AudioMessage` serde tests — these will be replaced with binary frame tests

  **WHY Each Reference Matters**:
  - `stream.rs:50-119` is the EXACT code being rewritten — executor must understand the PTT press → preroll → streaming loop flow
  - `stream.rs:14-22` `AudioMessage` is being removed — executor must ensure no other code imports it
  - `stream.rs:153-222` existing tests are being replaced — executor removes them and writes new binary frame tests

  **Acceptance Criteria**:

  - [ ] First message on PTT press is `Message::Text` JSON with `ptt_channel`
  - [ ] Subsequent audio chunks are `Message::Binary` with header byte 0x02
  - [ ] Final message on PTT release is `Message::Binary` with `is_final=true`
  - [ ] `AudioMessage` struct removed from `stream.rs`
  - [ ] `cargo test --workspace` → PASS (0 failures)

  **Agent-Executed QA Scenarios**:

  ```
  Scenario: Rust build succeeds with new binary streaming
    Tool: Bash
    Preconditions: Task 1 complete
    Steps:
      1. cargo build --workspace 2>&1
      2. Assert: "Finished" in output, no errors
    Expected Result: Clean build
    Evidence: Terminal output captured

  Scenario: Binary streaming tests pass
    Tool: Bash
    Preconditions: Implementation complete
    Steps:
      1. cargo test --workspace -- stream 2>&1
      2. Assert: "test result: ok"
      3. Assert: ptt_start and binary frame tests present and passing
    Expected Result: All stream tests pass
    Evidence: Terminal output captured
  ```

  **Commit**: YES
  - Message: `feat(launcher): send binary audio frames to agent instead of JSON arrays`
  - Files: `src/ui-desktop/bridge/stream.rs`
  - Pre-commit: `cargo test --workspace`

---

- [x] 5. Path A Receiver: Update agent-service audio-ws.ts + index.ts to receive binary audio (TDD)

  **What to do**:

  **RED** — Write failing tests first:
  - TypeScript: Add/update tests in `agent-service/src/transport/audio-ws.test.ts` (create if doesn't exist):
    - `handles ptt_start JSON message with channel context`: Send JSON text frame with `{ type: "ptt_start", ptt_channel: {...} }`, assert `onAudio` NOT called (it's metadata only).
    - `handles binary audio_capture frame`: Send binary buffer with header 0x02 + PCM16 payload, assert `onAudio` called with correct `Buffer` and channel from previous `ptt_start`.
    - `handles is_last binary frame`: Send binary frame with is_last flag, assert `onAudio` called with `isLast=true`.
  - Run: `npm test` → FAIL

  **GREEN** — Implement:
  1. Modify `startAudioServer` in `audio-ws.ts`:
     - Track per-connection state: `let currentChannel: PttChannelContext | null = null;`
     - Handle `Message` event with type detection:
       - If `typeof data === 'string'` (or check opcode): Parse as JSON. If `type === "ptt_start"`, store `ptt_channel` in connection state. Do NOT call `onAudio`.
       - If `Buffer` (binary): Use `decodeBinaryAudioFrame(data)` from `binary-audio.ts`. Assert `msgType === MSG_TYPE_AUDIO_CAPTURE`. Convert payload Buffer to `Int16Array` for the callback (or change callback to accept Buffer — see below).
     - Call `onAudio(payload, currentChannel, frame.isFinal)`
  2. Update `onAudio` callback type signature:
     - Change from `(audioChunk: number[], channel, isLast) => void` to `(audioBuffer: Buffer, channel, isLast) => void`
     - This is cleaner — raw bytes in, raw bytes out
  3. Update `index.ts` `onAudio` handler (lines 197-236):
     - Currently: `const pcm16 = new Int16Array(audioChunk); const base64Audio = Buffer.from(pcm16.buffer).toString("base64");`
     - New: `const base64Audio = audioBuffer.toString("base64");` — direct Buffer→base64, no intermediate Int16Array conversion
  4. Run: `npm test` → PASS

  **REFACTOR** — Clean up:
  - Remove `isAudioMessage` JSON validator function from `audio-ws.ts` (no longer needed)
  - Remove `AudioMessage` type from `audio-ws.ts`
  - Update `AudioServerOptions.onAudio` type signature
  - Run: `npm test` → PASS

  **Must NOT do**:
  - Do not change how xAI receives audio — `xaiClient.sendAudio(base64Audio)` stays the same
  - Do not modify `formatChannelLog` or `buildChannelSystemPrompt` — they use `PttChannelContext` which is still provided via JSON `ptt_start`

  **Recommended Agent Profile**:
  - **Category**: `unspecified-high`
    - Reason: WebSocket binary reception + callback type change across modules
  - **Skills**: `[]`
  - **Skills Evaluated but Omitted**:
    - `playwright`: No browser work

  **Parallelization**:
  - **Can Run In Parallel**: YES (with Task 3)
  - **Parallel Group**: Wave 3 (after Task 4)
  - **Blocks**: Task 6
  - **Blocked By**: Tasks 1, 4

  **References**:

  **Pattern References**:
  - `agent-service/src/transport/audio-ws.ts:84-114` — `startAudioServer` — the exact function being modified
  - `agent-service/src/transport/audio-ws.ts:28-34` — `AudioMessage` type — being removed
  - `agent-service/src/transport/audio-ws.ts:36-50` — `isAudioMessage` validator — being removed

  **API/Type References**:
  - Task 1 output: `agent-service/src/transport/binary-audio.ts` — `decodeBinaryAudioFrame()`, `MSG_TYPE_AUDIO_CAPTURE`
  - `agent-service/src/index.ts:197-236` — `startAudioServer({ onAudio: ... })` — the callback that must be updated
  - `agent-service/src/index.ts:209-210` — Base64 conversion point: `Buffer.from(pcm16.buffer).toString("base64")` → simplifies to `audioBuffer.toString("base64")`

  **Test References**:
  - `agent-service/tests/e2e/audio-pipeline.test.ts` — E2E test that sends audio — MUST be updated to send binary frames instead of JSON

  **WHY Each Reference Matters**:
  - `audio-ws.ts:84-114` is the server being rewritten — executor sees current JSON-only parsing
  - `index.ts:197-236` is the callback consumer — executor must update it to match new signature
  - `audio-pipeline.test.ts` will BREAK if not updated — it sends JSON audio messages which the new server won't understand

  **Acceptance Criteria**:

  - [ ] `audio-ws.ts` handles both `ptt_start` JSON and binary audio frames
  - [ ] `onAudio` callback receives `Buffer` instead of `number[]`
  - [ ] `index.ts` converts Buffer→base64 directly (no intermediate Int16Array)
  - [ ] `isAudioMessage` and `AudioMessage` type removed from `audio-ws.ts`
  - [ ] `npm test` in `agent-service/` → PASS (0 failures)

  **Agent-Executed QA Scenarios**:

  ```
  Scenario: Agent-service handles binary audio from launcher
    Tool: Bash
    Preconditions: Tasks 1, 4 complete
    Steps:
      1. cd agent-service && npm test 2>&1
      2. Assert: all tests pass, 0 failures
      3. Assert: audio-ws binary frame tests present and passing
    Expected Result: Audio server correctly parses binary frames
    Evidence: Terminal output captured

  Scenario: E2E audio pipeline test passes with binary format
    Tool: Bash
    Preconditions: Implementation complete
    Steps:
      1. cd agent-service && npm test -- audio-pipeline 2>&1
      2. Assert: test passes (updated to send binary frames)
    Expected Result: E2E pipeline works with binary audio
    Evidence: Terminal output captured
  ```

  **Commit**: YES
  - Message: `feat(agent): receive binary audio frames from launcher instead of JSON arrays`
  - Files: `agent-service/src/transport/audio-ws.ts`, `agent-service/src/index.ts`, `agent-service/tests/e2e/audio-pipeline.test.ts`
  - Pre-commit: `cd agent-service && npm test`

---

- [ ] 6. Integration tests: Verify both paths end-to-end + regression for JSON messages (TDD)

  **What to do**:

  **RED** — Write failing tests first:
  - Rust: Add integration test:
    - `test_binary_audio_roundtrip_byte_exact`: Encode known PCM16 samples `[i16::MIN, 0, i16::MAX]` into binary frame → decode → assert exact byte equality.
    - `test_json_tool_request_still_works_after_binary_audio`: Serialize a `ToolRequest` as JSON text, deserialize, assert all fields intact — regression test proving non-audio messages unaffected.
  - TypeScript: Add integration test:
    - `binary audio round-trip preserves exact PCM16 data`: Encode PCM16 Buffer → binary frame → decode → assert `Buffer.equals`.
    - `JSON tool_request unaffected by binary audio changes`: Verify `coordinator.sendToolRequest` still sends JSON string.
  - Run: tests → FAIL (or PASS if implementations are correct from Tasks 2-5, which is the GREEN state)

  **GREEN** — If tests pass (they should from previous tasks), this is verification only.

  **Must NOT do**:
  - Do not add new functionality — this is a verification task only
  - Do not attempt live WebSocket testing between processes — unit/integration tests only

  **Recommended Agent Profile**:
  - **Category**: `unspecified-low`
    - Reason: Verification task — writing tests against already-implemented code
  - **Skills**: `[]`
  - **Skills Evaluated but Omitted**:
    - `playwright`: No browser work

  **Parallelization**:
  - **Can Run In Parallel**: NO
  - **Parallel Group**: Wave 3 (solo, after Tasks 2-5)
  - **Blocks**: Task 7
  - **Blocked By**: Tasks 2, 3, 4, 5

  **References**:

  **Pattern References**:
  - All files from Tasks 1-5 — this task tests the integration of all changes

  **Test References**:
  - `src/adapters/transport/ws.rs:262-498` — Existing test patterns
  - `agent-service/tests/e2e/audio-pipeline.test.ts` — Existing E2E test patterns

  **WHY Each Reference Matters**:
  - These tests prove the entire binary optimization works end-to-end without introducing regressions

  **Acceptance Criteria**:

  - [ ] `cargo test --workspace` → PASS (0 failures, includes integration tests)
  - [ ] `npm test` in `agent-service/` → PASS (0 failures, includes integration tests)
  - [ ] Byte-exact round-trip: `[i16::MIN, 0, i16::MAX]` survives encode→decode
  - [ ] JSON messages (tool_request, transcript, health, overlay) still serialize/deserialize correctly

  **Agent-Executed QA Scenarios**:

  ```
  Scenario: Full Rust test suite passes
    Tool: Bash
    Preconditions: Tasks 1-5 complete
    Steps:
      1. cargo test --workspace 2>&1
      2. Assert: "test result: ok"
      3. Assert: 0 failures
      4. Assert: binary_audio, stream, playback, and ws tests all present
    Expected Result: Complete Rust test suite green
    Evidence: Terminal output captured

  Scenario: Full agent-service test suite passes
    Tool: Bash
    Preconditions: Tasks 1-5 complete
    Steps:
      1. cd agent-service && npm test 2>&1
      2. Assert: all tests pass, 0 failures
      3. Assert: binary-audio, coordinator, audio-ws tests all present
    Expected Result: Complete TS test suite green
    Evidence: Terminal output captured

  Scenario: Regression — non-audio JSON messages unaffected
    Tool: Bash
    Preconditions: Integration tests written
    Steps:
      1. cargo test --workspace -- test_json_tool_request_still_works 2>&1
      2. Assert: test passes
      3. cd agent-service && npm test -- coordinator 2>&1
      4. Assert: tool_request JSON tests pass
    Expected Result: Non-audio messages completely unaffected by binary changes
    Evidence: Terminal output captured
  ```

  **Commit**: YES (groups with previous)
  - Message: `test(transport): add integration tests for binary audio round-trip and JSON regression`
  - Files: test files only
  - Pre-commit: `cargo test --workspace && cd agent-service && npm test`

---

- [ ] 7. Update contracts, documentation, and cleanup

  **What to do**:
  1. Update `contracts/audio-response.schema.json`:
     - Add a note that this schema is **deprecated for IPC** — audio responses now use binary WebSocket frames
     - Keep the schema file for reference (xAI still uses base64 internally)
     - Or: Create a new `contracts/binary-audio-frame.md` documenting the binary format
  2. Update `docs/ipc/core-agent.md`:
     - Replace "Audio Response Streaming" section with binary frame protocol specification
     - Document that `audio_response` now uses `Message::Binary` frames, not JSON
     - Include the binary header layout table from this plan
     - Keep the `is_final` behavior documentation (drain resampler buffer)
     - Update example to show binary frame hex layout instead of JSON
  3. Update `docs/ipc/launcher-agent-audio.md`:
     - Replace "Message Format" section with new binary protocol
     - Document `ptt_start` JSON message (first frame per PTT press)
     - Document binary audio_capture frames (subsequent frames)
     - Remove `AudioMessage` JSON example
     - Update the sequence diagram to reflect `ptt_start` JSON → binary audio → binary final
     - Remove `context` and `timestamp_ms` from field table (no longer sent)
  4. Verify no stale references:
     - Grep for "base64" in docs — should only reference xAI boundary
     - Grep for "AudioMessage" in docs — should be removed/updated
     - Grep for old JSON audio format examples — update or remove

  **Must NOT do**:
  - Do not delete `audio-response.schema.json` entirely — it still documents the xAI-facing format
  - Do not update unrelated documentation
  - Do not create new markdown files outside `docs/` and `contracts/`

  **Recommended Agent Profile**:
  - **Category**: `writing`
    - Reason: Pure documentation update task
  - **Skills**: `[]`
  - **Skills Evaluated but Omitted**:
    - `playwright`: No browser work
    - `git-master`: Simple commit, no complex git ops

  **Parallelization**:
  - **Can Run In Parallel**: NO
  - **Parallel Group**: Wave 4 (final)
  - **Blocks**: None
  - **Blocked By**: Task 6

  **References**:

  **Documentation References**:
  - `contracts/audio-response.schema.json` — Schema being updated/deprecated
  - `docs/ipc/core-agent.md:101-132` — "Audio Response Streaming" section being rewritten
  - `docs/ipc/launcher-agent-audio.md:1-101` — Entire doc being updated for binary format
  - Binary Frame Protocol Specification section of this plan — authoritative source for new docs

  **WHY Each Reference Matters**:
  - These are the EXACT files being edited — executor opens them and replaces the relevant sections
  - The protocol spec in this plan is the canonical source — docs must match it exactly

  **Acceptance Criteria**:

  - [ ] `docs/ipc/core-agent.md` documents binary audio frame format with header layout table
  - [ ] `docs/ipc/launcher-agent-audio.md` documents `ptt_start` JSON + binary audio frames
  - [ ] `contracts/audio-response.schema.json` has deprecation note for IPC usage
  - [ ] No stale "base64" references in IPC docs (except xAI boundary context)
  - [ ] No stale "AudioMessage" JSON format references in docs

  **Agent-Executed QA Scenarios**:

  ```
  Scenario: Documentation references are consistent
    Tool: Bash
    Preconditions: Docs updated
    Steps:
      1. grep -r "base64" docs/ipc/ (using Grep tool)
      2. Assert: only references are in context of xAI/historical, not current IPC format
      3. grep -r "AudioMessage" docs/ipc/
      4. Assert: no references to old JSON AudioMessage format
    Expected Result: Docs consistently describe binary format
    Evidence: Grep output captured

  Scenario: All markdown files are valid
    Tool: Bash
    Preconditions: Docs updated
    Steps:
      1. Verify docs/ipc/core-agent.md contains "Binary" or "binary" in audio section
      2. Verify docs/ipc/launcher-agent-audio.md contains "ptt_start" and "binary"
      3. Verify contracts/audio-response.schema.json contains deprecation note
    Expected Result: All docs updated with binary format references
    Evidence: File contents captured
  ```

  **Commit**: YES
  - Message: `docs(ipc): update audio protocol docs for binary frames, deprecate JSON/base64 format`
  - Files: `contracts/audio-response.schema.json`, `docs/ipc/core-agent.md`, `docs/ipc/launcher-agent-audio.md`
  - Pre-commit: none (docs only)

---

## Commit Strategy

| After Task | Message | Files | Verification |
|------------|---------|-------|--------------|
| 1 | `feat(transport): add binary audio frame protocol module (Rust + TS)` | binary_audio.rs, binary-audio.ts, tests | `cargo test && npm test` |
| 2 | `feat(core): accept binary audio frames in WS server, update AudioPlaybackSink to raw bytes` | runtime.rs, main.rs, playback.rs, ws.rs | `cargo test --workspace` |
| 3 | `feat(agent): send binary audio frames to core instead of JSON/base64` | coordinator.ts, coordinator.test.ts | `npm test` |
| 4 | `feat(launcher): send binary audio frames to agent instead of JSON arrays` | stream.rs | `cargo test --workspace` |
| 5 | `feat(agent): receive binary audio frames from launcher instead of JSON arrays` | audio-ws.ts, index.ts, audio-pipeline.test.ts | `npm test` |
| 6 | `test(transport): add integration tests for binary audio round-trip and JSON regression` | test files | `cargo test && npm test` |
| 7 | `docs(ipc): update audio protocol docs for binary frames, deprecate JSON/base64 format` | schema, docs | none |

---

## Success Criteria

### Verification Commands
```bash
cargo test --workspace          # Expected: test result: ok. 0 failed.
cd agent-service && npm test    # Expected: all tests pass
```

### Final Checklist
- [ ] All "Must Have" present — binary frames on both paths, TDD, LE byte order
- [ ] All "Must NOT Have" absent — no xAI changes, no non-audio message changes, no compression
- [ ] All Rust tests pass (`cargo test --workspace`)
- [ ] All TypeScript tests pass (`npm test` in agent-service)
- [ ] Zero base64 in audio hot path (only at xAI boundary in `index.ts`)
- [ ] Docs updated with binary frame protocol specification

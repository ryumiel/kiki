# Binary Wire Contract Fixtures

This directory contains shared binary fixture files consumed by both the Rust and TypeScript test suites to verify byte-for-byte wire format agreement between the two codec implementations.

The directory also holds JSON instance fixtures (`capabilities-catalog.json`, the `capability-*.json` set, the `stream-frame-*.json` set, and `unified-state-full.json`); `scripts/contracts/validate-contracts.js` pairs each with its schema. `unified-state-full.json` is a generated, ignored fixture: the Rust producer creates it locally, and CI transfers the current-run artifact to Rio's artifact-mode consumers. The [contract registry](../README.md#generated-verification-artifacts) owns its authority, retention, and consumer rules. The rest of this document covers the binary audio fixtures only.

`native-client.json` contains positive and negative directional message fixtures
for the intended native-client contract, including codec canonicality and action
identity. The same validation command checks them using the required formats and
checks wire-profile/schema consistency. They establish contract
coverage, not an implemented runtime or Rust/TypeScript transport conformance.

## What These Fixtures Are

The Rust `RioAudioSender` sends binary WebSocket frames to the TypeScript rio service. Both sides have independent codec implementations:

- **Rust**: `crates/kiki-dcs/src/transport/binary_audio.rs` — `encode()` / `decode()`
- **TS**: `rio/src/transport/binary-audio.ts` — `encodeBinaryAudioFrame()` / `decodeBinaryAudioFrame()`

These fixtures ensure that the two codecs agree on the exact byte layout of every frame type. Any drift in encoding (byte order, flag positions, header size) will cause a test failure in whichever side diverged.

## Wire Format

Each binary frame has a 6-byte header followed by an optional PCM16 LE payload:

```
Byte 0:     msgType       (0x02 = MSG_TYPE_AUDIO_CAPTURE)
Bytes 1–4:  sampleRate    (uint32 little-endian, e.g. 24000 = 0xC0 0x5D 0x00 0x00)
Byte 5:     flags         (bit 0 = isFinal: 0x01 = true, 0x00 = false)
Bytes 6+:   PCM16 payload (int16 little-endian samples, may be empty)
```

## Fixture Files

| File | Description |
|------|-------------|
| `data-frame-4samples.bin` | Audio capture frame with 4 PCM16 samples `[i16::MIN, 0, i16::MAX, 42]`, `is_final=false` |
| `data-frame-empty.bin` | Audio capture frame with empty payload, `is_final=false` |
| `sentinel-frame.bin` | Audio capture sentinel frame with empty payload, `is_final=true` |
| `data-frame-single-sample.bin` | Audio capture frame with 1 PCM16 sample `[12345]`, `is_final=false` |
| `fallback-metadata.json` | The exact JSON text frame Rust sends before the binary frames |
| `manifest.json` | Describes each fixture with expected decoded field values |

## How to Regenerate Fixtures

If the wire protocol changes intentionally, regenerate the fixtures by running the PowerShell script (Windows) or the Rust fixture generation test:

```powershell
# Windows PowerShell
powershell -ExecutionPolicy Bypass -File contracts/fixtures/gen_fixtures.ps1
```

After regeneration, run both test suites to confirm both sides agree on the new format:

```bash
cargo test -p kiki-dcs binary_audio
npm exec -- vitest run --dir rio/src/transport binary-audio.contract.test.ts
npm run validate:contracts
```

Commit the regenerated `.bin` and `.json` files.

## How Both Sides Consume Fixtures

**Rust** (`crates/kiki-dcs/src/transport/binary_audio.rs`):
- Tests use `env!("CARGO_MANIFEST_DIR")` to locate `contracts/fixtures/`
- Each test reads a `.bin` file, calls `decode()`, asserts all fields match `manifest.json`
- Also re-encodes from expected values and asserts byte-for-byte equality

**TypeScript** (`rio/src/transport/binary-audio.contract.test.ts`):
- Tests use `__dirname` + `../../../contracts/fixtures/` to locate fixtures
- Manifest-driven loop decodes and validates every fixture entry
- Focused per-fixture tests with explicit sample value assertions
- Re-encode roundtrip asserts byte-for-byte equality

**validate-contracts.js** (`scripts/contracts/validate-contracts.js`):
- Runs via `npm run validate:contracts`
- Inline JS header decode (no TS module import) reads each `.bin` fixture
- Validates decoded fields against `manifest.json` entries
- Reports `Binary fixture validation passed: N fixtures`

## What to Do When the Wire Protocol Changes

1. Update the Rust `encode()` / `decode()` implementation
2. Update the TS `encodeBinaryAudioFrame()` / `decodeBinaryAudioFrame()` implementation
3. Regenerate fixtures (see above)
4. Update `manifest.json` with new expected field values if needed
5. Run both test suites and `validate:contracts` to confirm agreement
6. Commit the updated fixture files alongside the codec changes

## dispatch Safety

The TS receiver's `isJsonBuffer()` function at `audio-ws.ts` routes frames whose first byte is `0x7B` (`{`) or `0x5B` (`[`) to the JSON parser. `MSG_TYPE_AUDIO_CAPTURE = 0x02` intentionally avoids both values. Both the Rust and TS test suites assert this invariant explicitly. The `dispatch_safe_first_bytes_must_not_be` field in `manifest.json` documents the forbidden values.

The `owned_output` manifest section lists generated identified-output frames, including single-dimension invalid cases. The [binary profile](../rio-audio-output-v1.json) owns their layout. Run `gen_fixtures.ps1` to regenerate them; both codec suites decode every case and round-trip valid bytes. Ordering and endpoint state are outside these fixtures.

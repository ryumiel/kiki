# Binary Wire Contract Fixtures

This directory contains binary fixture files for the Rust codec and contract validator.

The directory also holds JSON instance fixtures (`capabilities-catalog.json`, the `capability-*.json` set, the `stream-frame-*.json` set, and `unified-state-full.json`); `scripts/contracts/validate-contracts.js` pairs each with its schema. `unified-state-full.json` is a generated, ignored fixture: the Rust producer creates it locally, and CI transfers the current-run artifact to artifact-mode consumers. The [contract registry](../README.md#generated-verification-artifacts) owns its authority, retention, and consumer rules. The rest of this document covers the binary audio fixtures only.

`native-client.json` contains positive and negative directional message fixtures
for the intended native-client contract, including codec canonicality and action
identity. The same validation command checks them using the required formats and
checks wire-profile/schema consistency. They establish contract
coverage, not an implemented runtime or Rust/TypeScript transport conformance.

## How to Regenerate Fixtures

If the wire protocol changes intentionally, regenerate the fixtures by running the PowerShell script (Windows):

```powershell
# Windows PowerShell
powershell -ExecutionPolicy Bypass -File contracts/fixtures/gen_fixtures.ps1
```

After regeneration, run the codec tests and contract validation:

```bash
cargo test -p kiki-dcs binary_audio
npm run validate:contracts
```

Commit the regenerated `.bin` and `.json` files.

## Core playback

The `owned_output` manifest section lists generated identified-output frames, including single-dimension invalid cases. The [binary profile](../rio-audio-output-v1.json) owns their layout. Run `gen_fixtures.ps1` to regenerate them; the codec tests decode the cases and round-trip valid bytes. Ordering and endpoint state are outside these fixtures.

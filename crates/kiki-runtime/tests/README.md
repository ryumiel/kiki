# kiki-runtime Tests

## How To Run

```powershell
cargo test -p kiki-runtime
cargo test -p kiki-runtime --test speech_integration
cargo test -p kiki-runtime ptt::event_loop
cargo check -p kiki-runtime --no-default-features
```

## What Is Covered

- `tests/speech_integration.rs` exercises speech-related runtime integration paths under the normal crate feature set.
- `src/ptt/event_loop/integration_tests.rs` covers press/release orchestration, session ownership, and event-side effects without requiring Tauri.
- Additional unit tests live beside the runtime, bridge, audio, and PTT modules.

## Notes

- Default features enable audio, gamepad, and local speech surfaces; `--no-default-features` is the quickest compile-time boundary check for headless-safe builds.
- These tests use runtime-local fakes and mocks; they do not require DCS, the desktop frontend, or a running Agent Service.

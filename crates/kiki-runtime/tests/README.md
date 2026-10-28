# kiki-runtime Tests

## How To Run

```powershell
cargo test -p kiki-runtime
cargo test -p kiki-runtime --test speech_integration
cargo test -p kiki-runtime ptt::event_loop
cargo check -p kiki-runtime --no-default-features
```

## Parked F-14B Taxi Command Bench

Stop DCS and other Kiki instances, then run from the repository root:

```powershell
cargo test -p kiki-runtime --no-default-features --lib journey_tests --locked -- --test-threads=1
```

The bench binds the production command destination, localhost UDP 33491,
before creating the VAICOM client. A port conflict fails with a prerequisite
message; it never skips a test. Tests also serialize access within this test
binary. Run this command separately from other suites/processes that send
VAICOM commands. No DCS, microphone, Vosk model, Rio, or desktop UI is needed.

`fixtures/f14b-parked-taxi.json` describes synthetic hot, parked F-14B state
with two ATC recipients sharing a frequency. Frequencies in its VAICOM fields
are Hz; production conversion supplies MHz/kHz to the relevant consumers.
The requested Bravo Tower is the second entry, with unit ID 2002. These are
test identities, not identifiers from a real DCS mission.

`src/runtime/journey_tests.rs` sends the fixture through the production
VAICOM manager's state channel and updates BIOS/Lua values through the
WorldModel's normal update methods. It waits for the manager to publish state
and derives the validation context from that same model. The request then
passes through CoreRuntime, ToolBridge, the real bounded command queue,
VAICOM manager/executor, and UDP serialization. A test-owned socket decodes
the emitted packets, fails on malformed commands, and excludes periodic
RequestUpdate packets from action counts.

Assertions cover explicit and case-insensitive recipient names, matching unit
ID, taxi message key/ID/category, one action per accepted request, rejection
of unknown recipients and wrong frequency, and unchanged implicit selection
for null, empty, and non-string recipient values. State readiness and initial
command arrival each have a two-second deadline; the capture observes a
further 400 ms after the first action for duplicates, or 400 ms for rejected
requests. The manager is shut down and joined even after an assertion failure;
an abort-on-drop guard also covers setup failure.

A carrier regression replaces the second fixture recipient with an exported
`unknown` callsign and `John C. Stennis` fullname. It checks that the normalized
`Stennis` name accepted by validation reaches command execution with the same
unit ID, including case-insensitive requests. This exercises identity consistency
across the shared registry lookup without qualifying a carrier approach flight.

The takeoff cases replace the second recipient with Khanskaya and use captured
radio/export frequency values to exercise primary, alternate, and alternate-only
matching with sub-kHz noise. They require an admitted request to reach the
socket as message `4102` / `wMsgLeaderRequestTakeOff` with Khanskaya's unit ID,
and retain a wrong-frequency case that must emit no action. The fixture remains
synthetic; these cases do not prove an audible DCS response.

This is a command-boundary test, not live simulator qualification. It injects
assembled state rather than testing UDP state-chunk ingestion, does not
capture physical audio, and cannot prove DCS received or acted on a command.
Mission restart, stale-state recovery, queue rejection outcomes, and live DCS
response correlation are later journey units.

## What Is Covered

- `tests/speech_integration.rs` exercises speech-related runtime integration paths under the normal crate feature set.
- `src/ptt/event_loop/integration_tests.rs` covers press/release orchestration, session ownership, and event-side effects without requiring Tauri.
- Additional unit tests live beside the runtime, bridge, audio, and PTT modules.

## Notes

- Default features enable audio, gamepad, and local speech surfaces; `--no-default-features` is the quickest compile-time boundary check for headless-safe builds.
- These tests use runtime-local fakes and mocks; they do not require DCS, the desktop frontend, or a running Rio instance.

### Queue admission regressions

The parked journey module also holds a bounded command receiver to force full
queues and closes/drops it to prove closed-consumer rejection for COMMS and
Jester. It checks response, overlay, correlated action events and persisted logs,
exactly-once admission, explicit recovery without replay, and validation before
enqueue. These tests need no UDP ports. Production UDP journey tests remain the
separate command-boundary proof; queue admission alone is not DCS execution.

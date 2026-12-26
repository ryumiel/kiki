# kiki-runtime Tests

## How To Run

```powershell
cargo test -p kiki-runtime
cargo test -p kiki-runtime --test speech_integration
cargo test -p kiki-runtime ptt::event_loop
cargo check -p kiki-runtime --no-default-features
```

## Windows Rio listener checks

The default tests bind only loopback listeners. They query the Windows TCP
table for both address families and use Windows row fixtures for wildcard
matching and IPv6 scope checks.

```powershell
cargo test --locked -p kiki-runtime --lib supervisor::process::windows_rio_peer
```

Run the separate platform check only on a Windows host where opening an
ephemeral TCP listener on **all IPv4 interfaces** is permitted. It checks that
`GetExtendedTcpTable` reports the wildcard address, port and owning PID, then
checks that the listener conflicts with the same port on loopback. Record its
result separately. The default run lists this check as ignored.

```powershell
cargo test --locked -p kiki-runtime --lib supervisor::process::windows_rio_peer::tests::windows_reports_ipv4_wildcard_listener -- --ignored --exact
```

## Guarded Windows Integration Voice Lifecycle

The guarded fixtures start and retire real Core with per-fixture IPC tokens.
Each Core drains its own VAICOM command queue in process. This path sends no
VAICOM UDP packets and opens no VAICOM state or event sockets. Cases that need
VAICOM state seed the fixture world model directly.

The guarded voice, Core smoke, NetworkConfig bootstrap, and pending HTTP
retirement fixtures skip DCS-BIOS, DCS Lua, and the dedicated Core audio
WebSocket. They retain their own Core control and HTTP listeners. The control
handshake omits the audio port once the skipped audio startup settles.
Set `KIKI_TEST_REQUIRE_ISOLATED_CORE=1` during local validation to make
unit-test Core startups fail before any of these adapters can open a socket.

```powershell
cargo test --locked -p kiki-runtime --features audio-hardware --lib voice_lifecycle_tests -- --test-threads=4
```

The Windows desktop lifecycle and partial Integration setup-failure tests
also start through an explicit test-only option. The native child keeps a real
Integration owner and uses fixture-owned Core control and HTTP loopback
listeners. The child leaves installed Rio management, legacy voice, simulator
adapters, and the session-wide VR producer inactive. The lifecycle test confirms
that Core selected isolation before exercising the retained shutdown resource.

VAICOM serialization and UDP transport are covered separately by tests that
own their ephemeral loopback sockets.

The `smoke_core_runtime_initializes` test starts real Core with ephemeral Core
listeners and checks that Rio starts disconnected. It uses the same in-process
VAICOM fake on Windows and starts Core with VAICOM disabled on other platforms.

The NetworkConfig bootstrap subprocess reserves its Core listeners and the
conflicting environment port independently. The VAICOM frequency-mismatch
and unsupported `vaicom-live-test --send-intent` cases each own an ephemeral
loopback receiver and check that a rejected intent emits no datagram.

## Windows Rio v4 Keyless Verification

Build the keyless Go test executable from a clean source tree containing the
selected Rio base and the fixture test. Each child binds its own loopback
listener and runs the existing deterministic Go test server. This exercises
the voice transport. Product CLI lifecycle verification has its own gate.

Set the fixture path explicitly for the three Windows Integration cases. An
invalid configured path fails the run. Use the two-thread grouping for
connection readiness and transport verification.

```powershell
$fixture = Join-Path $env:TEMP 'kiki-rio-keyless.test.exe'
go -C kiki-rio test -tags kiki_keyless_fixture -c -o $fixture ./cmd/kiki-rio
if ($LASTEXITCODE) { throw 'Could not build the keyless Rio fixture' }
$env:KIKI_TEST_KEYLESS_RIO = (Resolve-Path -LiteralPath $fixture -ErrorAction Stop).Path
cargo test -p kiki-runtime --features audio-hardware --lib keyless_rio -- --nocapture --test-threads=2
cargo test -p kiki-runtime --features audio-hardware --lib keyless_fixture_children_have_independent_listeners
```

On readiness failure the harness reports the connection stage, error or
deadline, endpoint, and the Rio child's PID and status before cleanup. General
test runs without an explicit path can use the optional local fixture when it
exists.

## Managed Voice v4 on Windows

Run both Rust clients in a private management namespace from the repository
root. Each test owns a deterministic Rio child and uses synthetic media.

```powershell
$env:KIKI_TEST_MANAGED_RIO_EXE = Join-Path $PWD 'target/debug/managed-voice-test.exe'
$env:KIKI_RIO_TEST_MANAGEMENT_NAMESPACE = [guid]::NewGuid().ToString('N')
go -C kiki-rio build -tags kiki_windows_rio_verification -o $env:KIKI_TEST_MANAGED_RIO_EXE ./cmd/kiki-rio
if ($LASTEXITCODE) { throw 'Could not build managed Rio' }
cargo test -p kiki-runtime -p kiki-desktop --bin kiki-desktop --lib interrupt_and_recover -- --ignored
```

Each client holds the 481-sample reply, stops playback on a new press and
discards the input refused with `busy` / `media_active`. After reconnect,
the same operation accepts fresh input and the client drains the next reply.
Deterministic Rio cannot exercise provider history correction.

## Parked F-14B Taxi Command Bench

Run from the repository root; DCS and VoiceAttack may remain running:

```powershell
cargo test -p kiki-runtime --no-default-features --lib journey_tests --locked
```

Each harness retains a loopback UDP listener bound to port `0` and passes its
actual address to the VAICOM client. Tests and independent processes can run
concurrently without sharing command destinations. Setup errors fail the test
and never fall back to installed simulator endpoints. No DCS, microphone,
Vosk model, Rio, or desktop UI is needed for this command.

For controlled production-port occupancy and concurrent suite qualification,
run [test-vaicom-isolation.ps1](../../../scripts/test-vaicom-isolation.ps1):

```powershell
pwsh -NoProfile -File scripts/test-vaicom-isolation.ps1
```

This explicit qualification command owns sentinel listeners and therefore needs
the installed VAICOM ports free before it starts. Ordinary automated tests do
not have that prerequisite. The UDP and Core control TCP sentinels remain bound while two copies of each
affected Rust suite and Rio IPC suite run, fail on any datagram or TCP connection, and release their sockets
and owned child processes on failure. This proves transport isolation; it does
not qualify live taxi, takeoff, or mission restart.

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
- Additional unit tests live beside the runtime, audio, and PTT modules.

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

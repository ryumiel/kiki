# VAICOM Live Test Operational Guide

## TL;DR

> **Quick Summary**: Step-by-step guide to run `vaicom-live-test` against live DCS World to validate Kiki's VAICOM runtime-backed CLI stack.
> 
> **Prerequisites**: DCS with mission loaded (VAICOM Pro Lua scripts installed)
> 
> **Estimated Time**: 5-10 minutes (once prerequisites met)
> **Complexity**: Low (operational guide, not development)

---

## Context

### Architecture Overview

**The `kiki-tools` VAICOM CLIs replace the VAICOM Pro Application** during testing. They communicate directly with DCS World via the Lua scripts installed by VAICOM Pro. The VAICOM Pro Application must NOT be running during testing because both surfaces use the same UDP ports.

```
┌─────────────────────┐     UDP (33491/33492/44111)     ┌─────────────────┐
│      kiki-tools     │◄──────────────────────────────►│    DCS World    │
│ (runtime-backed CLI │                                │  (VAICOM Lua    │
│   and test tools)   │                                │   scripts)      │
└─────────────────────┘                                 └─────────────────┘
```

### What This Tests

The `vaicom-live-test` harness validates:

1. **Connection**: VAICOM Lua scripts are broadcasting state chunks (all 11 chunks received)
2. **State Parsing**: Mission data is correctly parsed (theatre, player callsign, recipients)
3. **Radio Frequency**: Player's radio is tuned to expected frequency
4. **Commands**: The tool sends a command and checks for matching radio traffic.

### When to Use

This tool is optional troubleshooting under the
[communication command verification policy](../../CONTRIBUTING.md#communication-command-verification).
Use it when investigating simulator behavior:

- To investigate VAICOM adapter or `kiki-tools` CLI behavior in a loaded mission
- To diagnose "comms not working" issues
- To capture evidence of VAICOM protocol behavior

---

## Prerequisites

For producer lifecycle and player-association evidence, use the separate
[producer recording procedure](#producer-association-recording) below. The
connection/command tests in this guide do not establish that association.

### Software Requirements

| Component | Version | Status Check |
|-----------|---------|--------------|
| DCS World | Any | Running with mission loaded |
| VAICOM Pro Lua Scripts | 3.0.8.1+ | Installed in DCS (via VAICOM Pro installer) |
| Rust Toolchain | stable channel (selected by [rust-toolchain.toml](../../rust-toolchain.toml)) | `rustc --version` |

**Important**: The VAICOM Pro **Application** must NOT be running. The `kiki-tools` CLIs replace it during testing and communicate directly with the VAICOM Lua scripts in DCS.

### Mission Requirements

For Arco11 test scenario:
- Mission: F-14 + S-3B Refueling Practice (Caucasus)
- Player callsign: "Colt11"
- Tanker: "Arco1-1" on 242.0 MHz

### Pre-Flight Checklist

- [ ] DCS running with mission loaded
- [ ] Active pause enabled (optional but recommended)
- [ ] VAICOM Pro Application is **NOT running** (we replace it)
- [ ] F-14 cockpit loaded
- [ ] Radio tuned to 242.0 MHz (for Arco tests)
- [ ] No other applications using ports 33491, 33492, 44111

---

## Build Instructions

### Build Release Binary

The repository configures `lld-link` for the Windows MSVC target in
`.cargo/config.toml`. Build from the repository root so Cargo applies that
configuration:

```powershell
cargo build -p kiki-tools --features scenario-yaml --bin vaicom-live-test --release
```

**Expected output**: Compiles with warnings (unused imports), no errors.

**Binary location**: `target/release/vaicom-live-test.exe`

---

## Running Tests

### Quick Connection Test

Validates VAICOM is broadcasting. Without expectations, the batch ends after
the connection check unless `--debug` requests a separate state capture:

```powershell
cargo run -p kiki-tools --features scenario-yaml --bin vaicom-live-test -- `
  --batch `
  --timeout-ms 5000
```

**Success output**:
```json
{
  "timestamp": "1234567890",
  "checks": [
    {
      "name": "VAICOM Connection",
      "success": true,
      "message": "All 11 state chunks received. Last chunk: {\"cid\":11,\"client\":\"VAICOMPRO\"...}"
    }
  ],
  "overall_success": true
}
```

**Failure output** (VAICOM not running):
```json
{
  "timestamp": "1234567890",
  "checks": [
    {
      "name": "VAICOM Connection",
      "success": false,
      "message": "Timed out waiting for all VAICOM chunks. Received: []/11"
    }
  ],
  "overall_success": false
}
```

### Full Scenario Test

Validates connection, state, radio, and commands:

```powershell
cargo run -p kiki-tools --features scenario-yaml --bin vaicom-live-test -- `
  --batch `
  --timeout-ms 15000 `
  --expect tests/scenarios/vaicom-live-arco11.yaml
```

### Interactive REPL Mode

For manual exploration and debugging:

```powershell
cargo run -p kiki-tools --features scenario-yaml --bin vaicom-live-test
```

**Commands**:

| Key | Command | Description |
|-----|---------|-------------|
| 1 | `connection` | Check VAICOM heartbeat |
| 2 | `state` | Display current state (theatre, callsign, radios, recipients) |
| 3 | `request` | Send RequestUpdate to VAICOM |
| 4 | `events` | Listen for radio events (5 seconds) |
| q | `quit` | Exit REPL |

---

## CLI Reference

### Core CLI (recommended for quick testing)

The `kiki-cli` binary provides the shared VAICOM command path. Use its help output for
available subcommands and each subcommand's options:

```powershell
cargo run --bin kiki-cli -- vaicom --help
cargo run --bin kiki-cli -- vaicom send-intent --help
```

For other nested options, use `kiki-cli vaicom <COMMAND> --help`, continuing through
nested subcommands as needed. The examples below are representative workflows.

**Examples**:

```powershell
# Send ground power command
cargo run --bin kiki-cli -- vaicom send-intent COMMS.GROUND_POWER_ON

# List all intents with DCS IDs
cargo run --bin kiki-cli -- vaicom list-intents

# Check VAICOM connection status
cargo run --bin kiki-cli -- vaicom status --timeout-ms 5000
```

### Live Test CLI (batch/REPL/expectations)

The `vaicom-live-test` binary provides batch testing with YAML expectations and an interactive
REPL. Its help output owns the options and defaults:

```powershell
cargo run -p kiki-tools --features scenario-yaml --bin vaicom-live-test -- --help
```

The workflow examples elsewhere in this guide show representative uses of those options.

> **Note**: Both CLIs use the same workspace intent table and VAICOM command path. `vaicom-live-test --send-intent` delegates to the shared Rust `send_intent_direct()` flow rather than duplicating logic.

Recognized commands without a verified mapping report `NOT_IMPLEMENTED` and
exit unsuccessfully without sending a command. The targeted `kiki-cli` forms
also reject these commands before requesting simulator state. See
[carrier mapping coverage](../ipc/vaicom-dcs-udp.md#carrier-message-identity).

### Exit Codes

| Code | Meaning | Action |
|------|---------|--------|
| 0 | All checks passed | Success - proceed with confidence |
| 1 | One or more checks failed | Review JSON output for failures |
| 2 | Precondition failure | Connection failed or expectations file invalid |

---

## Expectations File Format

```yaml
metadata:
  name: "Test Name"
  description: "Optional description"

expected_theatre: "Caucasus"
expected_player_callsign: "Colt11"
expected_recipients:
  - "Arco1-1"
  - "Texaco2-1"
expected_radio_freq: 242.0

command_tests:
  - name: "Request Refuel from Arco"
    intent: "COMMS.TANKER_REQUEST_REFUEL"
    recipient: "Arco1-1"
    expected_result: "Executed"  # or "Blocked"
    expected_reason: null        # provide nonblank text for "Blocked"
```

For batch command checks, specify the exact recipient callsign from the
captured state. The tool requires a distinct, known player callsign and one
case-insensitive recipient match with a nonzero unit ID in the command's
category. Missing identity, ambiguous resolution or listener setup failure
prevents transmission.

`Executed` checks for a [radio event](../ipc/vaicom-dcs-udp.md#radio-events-port-44111)
with the command ID and text in the form `recipient, player, message`. Both
callsigns must match in full, ignoring case and surrounding whitespace.
This form occurs in NATO tanker calls. Other formats, including shortened
callsigns, can leave the check inconclusive. [Radio communicator numbers](../arch/vaicom-comms-model.md)
cannot identify units. The tool checks the event key when available. Commands that share a numeric ID
across different keys require a matching key. For variants of one command,
the tool checks the reported ground toggle state, reconnaissance group and
range, or check-in duration. `Blocked` also requires the expected reason
in that same event's message body. Silence or unrelated traffic yields insufficient
evidence and exit code 1. A match confirms only observed traffic; simulator
execution or rejection remains unconfirmed.

### Creating Custom Scenarios

1. Copy `tests/scenarios/vaicom-live-arco11.yaml`
2. Modify fields to match your mission
3. Run with `--expect path/to/your-scenario.yaml`

---

## Troubleshooting

### Connection Issues

| Symptom | Cause | Solution |
|---------|-------|----------|
| "Timed out waiting for all VAICOM chunks" | DCS not in mission | Load a mission in DCS World |
| "Timed out waiting for all VAICOM chunks" | VAICOM Lua scripts not installed | Install VAICOM Pro to get the Lua scripts |
| "Timed out waiting for all VAICOM chunks" | Wrong port | Verify VAICOM Lua scripts using default ports (33492 for state) |
| "Timed out waiting for all VAICOM chunks" | Loopback bind misses packets on this machine | Retry with `--bind-ip 0.0.0.0` |
| "Failed to bind to UDP port" | Port in use by VAICOM Pro App | Close VAICOM Pro Application (we replace it) |
| "Failed to bind to UDP port" | Port in use by zombie process | Kill zombie processes: `taskkill /F /IM vaicom-live-test.exe` |

If the default `127.0.0.1` bind never receives chunks even though DCS is
patched and the relay chain is active, binding to `0.0.0.0` helps rule out a
Windows loopback-delivery quirk or a host-network configuration mismatch.

### Build Issues

| Symptom | Cause | Solution |
|---------|-------|----------|
| "scenario-yaml feature not enabled" | Missing feature flag | Add `--features scenario-yaml` to cargo command |

### State Parsing Issues

| Symptom | Cause | Solution |
|---------|-------|----------|
| Theatre mismatch | Wrong mission loaded | Load correct mission in DCS |
| Callsign mismatch | Mission uses different callsign | Update expectations YAML |
| No recipients | VAICOM not fully initialized | Wait a few seconds, retry |

### Command Issues

| Symptom | Cause | Solution |
|---------|-------|----------|
| "Unknown intent" | Invalid intent ID | Run `kiki-cli vaicom list-intents` to see available intents |
| Insufficient evidence | No matching event or missing reason | Check the selected unit, command, event feed and any expected reason |
| "Failed to create VAICOM client" | Command port blocked | Check port 33491 availability |
| Ground crew command has no effect | Wrong `reccat` or `insert` | Must use `reccat: "Crew"` and `insert: false` for ground commands |

---

## Port Reference

| Port | Protocol | Direction | Purpose |
|------|----------|-----------|---------|
| 33491 | UDP | Core or diagnostic client → VAICOM | Commands including `RequestUpdate` |
| 33492 | UDP | VAICOM → standalone diagnostics | State broadcast (chunks 1-11) |
| 44111 | UDP | VAICOM → standalone diagnostics | Radio events |

---

## Evidence Collection

For debugging or reporting issues, collect:

1. **JSON output**: Redirect to file with `> output.json`
2. **VAICOM logs**: `%APPDATA%\VAICOM PRO\Logs\`
3. **DCS logs**: `%USERPROFILE%\Saved Games\DCS\Logs\`

```powershell
# Save test output
cargo run -p kiki-tools --features scenario-yaml --bin vaicom-live-test -- `
  --batch --timeout-ms 15000 `
  --expect tests/scenarios/vaicom-live-arco11.yaml `
  > vaicom-test-results.json 2>&1
```

---

## Success Criteria

A complete successful test shows:

```json
{
  "timestamp": "...",
  "checks": [
    {"name": "VAICOM Connection", "success": true, "message": "Heartbeat received..."},
    {"name": "State Parsing", "success": true, "message": "Theatre: Caucasus, Callsign: Colt11..."},
    {"name": "Radio Frequency", "success": true, "message": "Tuned to 242.0 MHz..."},
    {"name": "Command: Request Refuel from Arco", "success": true, "message": "Observed matching radio event for wMsgLeaderRefueling (wmsg_id=4125, selectunit=42); simulator outcome unconfirmed"}
  ],
  "overall_success": true
}
```

Exit code: `0`

---

## Producer association recording

Verify observed sessions, seat-stable radio capture and cockpit invalidation.
Association means capture during Kiki's observed lifecycle; it does not guarantee
the original occurrence/seat of opaque native queued work. Record that limit
instead of requiring perfect callback attribution. A track replay is a new run,
not a continuation of the recorded session.

### Prepare the tested build

Use the target DCS version and F-14 variant. Record single-/multiplayer mode,
source revision and dirty diff, and producer file hashes. The operator controls
mission/seat/radio actions; these checks do not authorize automated transmissions.

Close DCS and VAICOM before a managed update. Preserve the installation/data-root
binding that owns its backups; do not create fresh state to bypass drift or an
unmanaged result. Example:

```powershell
$DcsRoot = 'D:/Program Files/Eagle Dynamics/DCS World'
$SavedGames = Join-Path $env:USERPROFILE 'Saved Games/DCS'
$env:KIKI_DATA_DIR = Join-Path $env:APPDATA 'Kiki'
$env:KIKI_TEST_JSON_LIBRARY = Join-Path $DcsRoot 'Scripts/JSON.lua'
lua scripts/dcs/tests/lifecycle.lua
cargo run -p kiki-tools --bin dcs-patcher -- --dcs-root $DcsRoot --saved-games $SavedGames status
cargo run -p kiki-tools --bin dcs-patcher -- --dcs-root $DcsRoot --saved-games $SavedGames --dry-run apply
cargo run -p kiki-tools --bin dcs-patcher -- --dcs-root $DcsRoot --saved-games $SavedGames --scope all apply
```

The fixture uses DCS's existing JSON library rather than a second parser.
`status` may exit1 for an available update. Inspect preflight and stop on drift,
unexpected files or failure; never manually append the panel over managed state.
This checkout's patcher embeds its Lua sources, so an older installed binary
does not contain the update. See the [patcher runbook](dcs-patcher-cli.md) for
selectors, backup custody and rollback.

Enable `Scripts/KikiProducerTrace.enabled` under the verified Saved Games profile
before launch. The optional `scripts/dcs/KikiProducerTraceHook.lua` may be copied
to that profile's `Scripts/Hooks/` for notification observations. Preserve and
inspect existing files rather than overwriting them blindly. Neither diagnostics
nor the observer grants registration authority or makes slot-admission decisions.

Create a fresh local evidence directory. Retain the source diff and hashes, DCS
version/variant, operator checklist and filtered `KIKI_PRODUCER_TRACE` lines from
that profile's `Logs/dcs.log`. Diagnostic contexts stop after2,000 events; a
`trace_limit_reached` marker means later coverage is incomplete. Traces omit radio
text, player names, unit identifiers and mission titles. Session/registration IDs
are local correlation values, not proof of original native work-item provenance.

For a state reconnect, retain the first `bridge_close`
([panel](../../scripts/vaicom-lua/Append.Core.RadioCommandDialogsPanel.lua)) or
`peer_close` ([Export](../../scripts/dcs/KikiExport.lua)) event and its preceding `state_chunk_queued`, `legacy_state_send`,
`peer_registered`, and `capture_admitted` events. `producer`, local `connection`,
issued `registration` on Export, `stage`, `reason`, `cid`, `wire_bytes`, and
`pending_bytes` locate the failure without dumping payloads. Panel
`bridge_registered` links its connection to the issued registration. A zero
`cid` means no validated chunk number was available. Byte counts describe the
failing operation; `pending_bytes` is unsent queue occupancy at that point.
`frame_bound` and `queue_bound` preserve the existing 65,536-byte wire and
256 KiB queue limits. `parse_*` identifies a fixed validation category;
`parse_codec` withholds the codec's potentially payload-bearing exception.
`registration_mismatch` means issued-tuple admission failed. `exception` uses
the recorded stage and never includes the thrown value in these bridge events.
Legacy-send `returned_error` or `exception` precedes the existing throwing
recovery path; it does not establish that the associated TCP lane failed first.

`state_utf8_replaced` records the numeric malformed-byte count for native state
text normalized at the producer. Valid UTF-8 and legacy UDP bytes are preserved;
unrecoverable native bytes become U+FFFD in associated state only. Replacement
can expand a frame, so the existing final wire/queue limits still apply. A
`parse_object` close without a bound failure can indicate malformed UTF-8 from
an unsanitized peer; keep the first event and correlation before assigning cause.
Do not log the offending recipient or mission text to identify its encoding.

When isolating the live probe, record whether a legacy state receiver owns
`127.0.0.1:33492`. The probe's update-command client does not bind that output
port. An absent UDP receiver can affect a connected sender on Windows; compare
the first diagnostic reason before attributing a reconnect to payload size or
normal production behavior. Do not bind a second receiver over an existing
diagnostic or VAICOM listener or raise bridge limits to make a capture pass.

### Native cases

A versioned Core must connect to seed the observed session and receive typed
producer events. Standalone CLI UDP status alone cannot establish that path.
Verify owner welcome/control/capture parsing as well as legacy state recovery.

On the Windows host running patched DCS, with the updated scripts loaded and the
operator in the cockpit, run the bounded read-only probe below. It connects to
local DCS as Core for five seconds, requests state and
requires an active welcome, typed telemetry and a complete panel state frame.
It reports capture counts without radio text. Radio capture requires actual
traffic during that interval; zero radio captures alone is not a failure.
Set `KIKI_DCS_LIVE_SECONDS` to1–120 seconds when an operator needs a longer
window to generate traffic; the default is five seconds.

```powershell
$env:KIKI_DCS_LIVE_TEST = '1'
cargo test --locked -p kiki-dcs --test producer_bridge live_observed_producer_smoke -- --ignored --nocapture
Remove-Item Env:KIKI_DCS_LIVE_TEST
```

Stop another versioned Core before the probe so it cannot replace the probe's
connection. Repeating the probe also tests a fresh challenge against the surviving
observed session; compare session IDs in the output.

| Case | Operator action | Expected observed behavior |
| --- | --- | --- |
| Startup | Enter cockpit, advance simulation and receive traffic | Export start/session_active; state/radio bridge_registered; typed telemetry, complete state frame and radio capture |
| Seat | Pilot → RIO → pilot with traffic active | Same session/radio registration; seat observations advance; old cockpit collection/unsent action canceled; fresh state registration/frame recovers |
| Slot | Choose another aircraft/slot | Same running session; new cockpit binding/registration and fresh qualified state; radio retained or an explicit native source gap |
| Spectator | Leave cockpit, hold, then return | Current cockpit unavailable during hold; no mission restart; source teardown/recovery qualified; history retained by its consumer |
| Restart | Stop/start the same title | Old session closes/ends; new observed start has a new session; known old registration/frame input rejected |
| Reconnect | Restart/reconnect Core without ending DCS mission | Surviving owner session unchanged; new challenged connection/snapshot; old connection cannot establish authority |
| Replacement | Reload the producer in an explicitly prepared case | Known old callbacks revoked; no unobserved synthetic start; unknown until supported lifecycle evidence |

Do not repeat unchanged cases merely to collect more traces. Fixture tests cover
duplicate/reordered captures, partial I/O, queue overflow, mixed/incomplete chunks
and deliberately retained old Lua closures. Native checks establish actual target
integration and observed recovery. Missing events are missing coverage, not proof
that a native callback never happened.

### Interpretation and cleanup

Report observed behavior, counterexamples and unavailable evidence separately.
Cross-context log/model-time order is not an engine happens-before guarantee.
Current-seat sampling cannot prove every intermediate transition. Opaque native
work may reach a current callback without exposing its original occurrence/seat;
qualify that uncertainty and audience rather than inventing provenance, pilot
acknowledgement or current clearance. Known stale Kiki identities still fail
admission. These documented native limits are accepted scope, not an additional
perfect-attribution completion gate.

With DCS closed, remove only the recording marker/observer you own to disable
diagnostics on the next launch. Preserve the evidence directory. To revert the
managed patch set, follow the patcher runbook using the same selectors/data root.
Revert restores its captured baseline, which may differ from the Kiki version
installed immediately before this test; restoring that version requires its known
bundle and a normal managed apply.

## Ownship accessor recording

This is native telemetry verification, separate from offline communication-command
checks. Use the managed preparation procedure above, with the existing installation
selectors and backup data root. A Saved Games-only dry run must name only the
intended exporter update before applying it. Do not copy over managed files or
reset their ownership state. Close DCS for apply; preserve the current installed
exporter hash and the managed backup/rollback information.

Enable the existing `Scripts/KikiProducerTrace.enabled` marker before launch.
The exporter emits at most one `event=ownship` diagnostic per second within the
existing 2,000-record cap. It records raw local x/y/z, self-data geographic values,
DCS-converted latitude/longitude and raw magnetic yaw. Null/unavailable values
stay unavailable. The probe below additionally records admitted session/player/
frame association and Core-normalized values, without radio text or pilot names:

```powershell
$env:KIKI_DCS_LIVE_TEST = '1'
$env:KIKI_DCS_OWNSHIP_CAPTURE = '1'
$env:KIKI_DCS_LIVE_SECONDS = '120'
cargo test --locked -p kiki-dcs --test producer_bridge live_observed_producer_smoke -- --ignored --nocapture
```

Stop another Core before this probe; it must not replace the probe connection.
Remove these environment overrides after capture. Retain stdout plus the matching
filtered producer log, exporter/source hashes and DCS build, terrain, F-14 variant,
seat, mission date and export-permission settings. The smoke result validates
transport only: an operator comparison is still required for physical semantics.

| Case | Operator comparison | Required evidence |
| --- | --- | --- |
| Heading | Hold cardinal and intermediate magnetic headings; cross north in both directions | Raw yaw, independently observed cockpit magnetic reference and normalized degrees at matching model times; sign, radians and `[0,360)` wrap without additional variation correction |
| Position | Hold a known airfield/ramp coordinate, then move north/east | Known WGS84 coordinates versus converted latitude/longitude; local x/z directions and meter units; no swapped axes/degrees; local y and self altitude recorded but altitude remains null unless its MSL reference is proved |
| Unavailable | Leave the aircraft or use an export-restricted mission, then return | Actual nil/error/permission/source-loss result, no north/zero fallback, observed withdrawal followed by a fresh associated capture |
| Binding | Pilot → RIO → pilot, then change slot | Same mission with changed cockpit registration/player association; old facts withdrawn and new qualified facts recovered |

Select native cases for the behavior under investigation; this table is not a
requirement to repeat all earlier lifecycle qualification for an ownship change.
Known-position and cockpit-magnetic spot checks establish accessor reference,
units and conversion on the sampled build. Deterministic wraparound, unavailable
values and stale-binding edges also have offline regression coverage. A native
sweep or additional lifecycle run is useful when samples disagree or a changed
source assumption needs that evidence. Record coverage limits explicitly.

Use separate bounded probes if a selected scenario takes longer than two minutes. Record
the magnetic reference and known coordinate values explicitly; a track file, API
name, successful socket connection or synthetic accessor fixture cannot establish
them. Unavailable/unsupported sources block only the corresponding promised fact.
Do not infer hidden positions for other aircraft or moving objects. A seat/slot
change preserves mission and discussion/radio history under the accepted observed
lifecycle rules, without promising original attribution of opaque native work.

Disable only the trace marker created for this run once capture is complete, with
DCS closed. Managed rollback follows the same data-root procedure above; it may
restore the pre-Kiki baseline, so retain the previous installed source bundle when
the desired rollback is the preceding Kiki version.

## Fixed navigation source recording

Use the existing managed preparation and producer trace procedure above. Confirm
exclusive ownership of the installed source, marker and backup binding before a
managed update; never replace another active diagnostic or repair build. Keep DCS
closed during writes. The [exporter](../../scripts/dcs/KikiExport.lua) and
[panel](../../scripts/vaicom-lua/Append.Core.RadioCommandDialogsPanel.lua) emit opt-in
navigation diagnostics through the same bounded trace, with per-capture ownship
export-permission checks. Raw route indices remain candidates, not cockpit labels.

Record the actual DCS build, legacy F-14 variant, terrain, source hashes and export
permissions. Connect the bounded [producer smoke](#producer-association-recording)
so the export telemetry loop is active; retain its output separately from filtered
navigation trace lines. The smoke validates transport, not coordinate semantics.

At a stable cockpit state, compare the fixed-point coordinates present in that
aircraft with the route candidates and DCS-converted geographic coordinates. Make
one CAP/Jester coordinate edit to one point, then compare again. Initial
mission-editor correspondence alone does not establish live synchronization.
Record exactly which labels and variants matched, failed or could not be qualified;
do not invent an absent FIX PT/IP/HB or silently relabel a generic route number.

If that edit or coordinate display is unavailable to the operator, record it as
unqualified and use a passive source/transport check; do not require an impossible
cockpit action or infer synchronization. The currently delivered route adapter is
explicitly unavailable; the [source guide](../knowledge/dcs-lua-api.md#fixed-navigation-source-qualification)
records the observed native limits. Capture once per explicitly prepared case;
preserve failures rather than automatically repeating a capped or interrupted run.
The 2,000-event diagnostic cap can end coverage before the bounded smoke finishes.
A passing smoke and a complete coordinate comparison are separate claims.

The panel probe records actual own-coalition main-reference access and a bounded
sample of terrain airdrome reference conversion. Verify the side against the
current player and compare an available known reference. Export/panel API absence
is a source-specific unavailable result; mission scripting documentation alone
does not prove access. Airfield reference points establish neither runway
thresholds, friendliness nor landing availability. Planned target/carrier points
remain fixed planned locations. No moving-object lookup is part of this procedure.

Choose only the native cases needed for the behavior under investigation. This is
a fixed-point/edit/source-access check, with no maneuver or heading sweep. Preserve
the observed limitations and disable only the marker owned by the capture, with
DCS closed. Hand installed-source and managed-backup custody back explicitly.

## Related Documentation

- [VAICOM Adapter](../../crates/kiki-dcs/src/vaicom/README.md)
- [VAICOM <-> DCS UDP](../ipc/vaicom-dcs-udp.md)
- [dcs-patcher CLI](dcs-patcher-cli.md)
- [Comms Intent Specifications](../specs/comms-intents.md)
- [Architecture Overview](../arch/overview.md)

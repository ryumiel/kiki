
# DCS-BIOS Testing Infrastructure (Mock DCS)

This document summarizes what DCS-BIOS already provides for testing, what it mocks, and how we can leverage it to test Kiki without running a real DCS mission.

## What upstream DCS-BIOS already has

### Unit test runner (LuaUnit)

DCS-BIOS unit tests are executed by running a standalone Lua script:

- `third_party/dcs-bios/Scripts/DCS-BIOS/test/TestSuite.lua`

This uses LuaUnit (`Scripts/DCS-BIOS/test/ext/luaunit.lua`) and requires the individual test files.

Upstream CI runs the tests with Lua 5.1.x and plain `lua`:

- `third_party/dcs-bios/.github/workflows/test.yml` runs:
  - `lua ./Scripts/DCS-BIOS/test/compile/LocalCompile.lua`
  - `lua ./Scripts/DCS-BIOS/test/TestSuite.lua`

### “Local compile” runner (loads BIOS.lua without DCS)

Upstream also provides a helper script to load DCS-BIOS’s export stack without starting DCS:

- `third_party/dcs-bios/Scripts/DCS-BIOS/test/compile/LocalCompile.lua`

This is primarily used to validate that modules load and to generate artifacts (addresses/aliases) in a standalone Lua environment.

## What is mocked (and what is not)

### Reference: DCS Export API stubs

The repository includes a standalone reference file that stubs out 25+ DCS Export API functions:

- `third_party/dcs-bios/Scripts/DCS-BIOS/test/compile/DCS_API_mocks.lua`

This file defines stubs for `LoGetModelTime()`, `LoGetSelfData()`, `GetDevice()`, `list_indication()`, `LoGetIndicatedAirSpeed()`, `LoGetAccelerationUnits()`, `LoGetADIPitchBankYaw()`, `LoGetSnares()`, `LoGetEngineInfo()`, `LoGetMechInfo()`, `LoGetAltitudeAboveSeaLevel()`, `LoGetMachNumber()`, and many more.

> **Important:** This file is **not automatically loaded** by either `LocalCompile.lua` or `TestSuite.lua`. Each unit test defines its own mock functions inline (e.g., `StateMachineTest.lua` defines its own `LoGetSelfData()`, `GetDevice()`, and `LoGetModelTime()` at lines 22–39). `DCS_API_mocks.lua` serves as a reference catalog of the DCS API surface and can be used as a starting point for custom mock exporters.
> **Note:** The default `LoGetSelfData()` stub returns `Name = "Test"`, not a real aircraft name. A mock exporter must override this with a valid aircraft name (e.g., `"F-14B"`).
> **Note:** The `CockpitDevice` class in `DCS_API_mocks.lua` does **not** define `update_arguments()`, which is called by `BIOSStateMachine:step()`. A custom mock exporter must add this method.

Important nuance: for a *running* export loop, `LoGetModelTime()` must advance; otherwise the state machine will rate-limit and stop emitting frames. The state machine enforces ~30 Hz via `next_step_time = curTime + 0.033` and a byte budget of `max_bytes_per_second = 11000`. Upstream's state-machine unit test demonstrates this by incrementing a `model_time` variable by `0.01` per call:

- `third_party/dcs-bios/Scripts/DCS-BIOS/test/StateMachineTest.lua`
- Core behavior lives in `third_party/dcs-bios/Scripts/DCS-BIOS/lib/BIOSStateMachine.lua`

For a practical mock exporter running at real-time 30 Hz, `LoGetModelTime()` should increment by `~0.033` per tick.

### Mocked: socket module (for unit tests / local compile)

Upstream’s unit tests do not open real UDP/TCP sockets.

The mechanism is **path-based shadowing**: `LocalCompile.lua` prepends `./Scripts/DCS-BIOS/test/compile/?.lua` to `package.path`. When `BIOS.lua` does `require("socket")`, Lua resolves it to `test/compile/socket.lua` (which returns a `MockSocket`) instead of the real LuaSocket. Unit tests separately import `MockSocket` / `MockServer` directly.

Relevant mock files:

- `third_party/dcs-bios/Scripts/DCS-BIOS/test/compile/socket.lua` — path-shadow entry point
- `third_party/dcs-bios/Scripts/DCS-BIOS/test/io/MockSocket.lua` — mock socket factory
- `third_party/dcs-bios/Scripts/DCS-BIOS/test/io/MockSocketConnection.lua` — base mock connection
- `third_party/dcs-bios/Scripts/DCS-BIOS/test/io/MockTCPSocketConnection.lua`
- `third_party/dcs-bios/Scripts/DCS-BIOS/test/io/MockUDPSocketConnection.lua`

This is great for deterministic unit tests, but it means the upstream test harness does *not* produce real multicast UDP traffic.

### Mocked: lfs.writedir()

Upstream uses a minimal `lfs.writedir()` stub so `Export.lua`/`BIOS.lua` path resolution works outside DCS:

- `third_party/dcs-bios/Scripts/DCS-BIOS/test/compile/lfs.lua`

### Not mocked / not provided: a ready-made “export loop” that emits real multicast

Upstream provides the export entrypoints (`LuaExportStart`, `LuaExportAfterNextFrame`, etc.) in:

- `third_party/dcs-bios/Scripts/DCS-BIOS/BIOS.lua`

But their compile/test harnesses typically avoid real networking.

If we want a true “mock DCS Lua server” that emits DCS-BIOS frames over UDP multicast for Kiki to ingest, we need to run `BIOS.lua` with a *real* `socket` implementation (LuaSocket), not the mock.

## How Kiki consumes DCS-BIOS

Kiki listens for DCS-BIOS multicast UDP frames on:

- Multicast: `239.255.50.10`
- UDP port: `5010`

These constants are defined in:

- [mod.rs](mod.rs)

We also have a built-in capture utility:

- CLI `trace` command in [crates/kiki-tools/src/cli/main.rs](../../../kiki-tools/src/cli/main.rs) (records UDP multicast traffic to JSON)

## Proposed approach: run DCS-BIOS BIOS.lua as a “mock exporter”

Goal: drive DCS-BIOS’s real export loop (state machine + module hooks) in a headless Lua process, so it emits real multicast UDP packets to `239.255.50.10:5010`.

### Requirements

1. Lua 5.1.x (upstream uses 5.1.5 in CI).
2. LuaSocket available so `require("socket")` resolves to the real LuaSocket module.
   - Note: `BIOS.lua` appends `;.\\LuaSocket\\?.lua` to `package.path` and `;.\\LuaSocket\\?.dll` to `package.cpath`, so one practical layout is to place LuaSocket under a local `LuaSocket/` folder in the working directory used to launch Lua.
3. Minimal DCS API stubs that are *dynamic* enough to keep the loop alive:
   - `LoGetModelTime()` must monotonically increase (increment by `~0.033` per tick for real-time).
   - `LoGetSelfData()` must return an aircraft name that maps to a loaded module. The DCS-BIOS F-14 module is named `"F-14"` internally, but the **aircraft names** matched by `LoGetSelfData().Name` are `"F-14B"`, `"F-14A-135-GR"`, and `"F-14A-135-GR-Early"`.
   - `GetDevice(0)` must return an object with `update_arguments()` and `get_argument_value(id)`. Note: upstream's `DCS_API_mocks.lua` does **not** include `update_arguments()` — use the `MockDevice` from `test/controls/MockDevice.lua` as a template instead.
   - `LoIsOwnshipExportAllowed()` should return `true`.

### Minimal loop structure (conceptual)

In a standalone Lua script (run with CWD = `third_party/dcs-bios`):

1. Load `Scripts/DCS-BIOS/test/compile/lfs.lua` (or provide `lfs.writedir()` yourself).
2. Define/override the DCS API functions you need (especially `LoGetModelTime()` and `LoGetSelfData()`).
3. `dofile("Scripts/DCS-BIOS/BIOS.lua")`.
4. Call `LuaExportStart()`.
5. Loop at ~30Hz and call `LuaExportAfterNextFrame()` (and optionally `LuaExportBeforeNextFrame()` if you need input processing).
6. Call `LuaExportStop()` on exit.

### Why this matches Kiki

DCS-BIOS’s default config already sends to the expected multicast group/port:

- `third_party/dcs-bios/Scripts/DCS-BIOS/BIOSConfig.lua` (`239.255.50.10:5010`)

So a BIOS.lua-driven exporter should produce packets directly consumable by Kiki's UDP listener.
### Caveat: TCP server also starts

`BIOSConfig.lua` also configures a TCP server on port `7778`. When running `BIOS.lua` with real LuaSocket, it will attempt to bind this TCP port as well. Either ensure port 7778 is available, or modify a local copy of `BIOSConfig.lua` with `tcp_config = {}` to disable it.
## Validation workflow (Kiki side)

Use the CLI trace tool to confirm we’re receiving packets:

1. Start the exporter (headless Lua running BIOS.lua).
2. In another terminal, run the trace command to capture a short window of multicast traffic.

The trace implementation and output format are in:

- [crates/kiki-tools/src/cli/standalone.rs](../../../kiki-tools/src/cli/standalone.rs) (`run_trace`)

After capturing, the resulting JSON can be replayed using the CLI `replay` command (same entrypoint file).

## Related: existing non-Lua mock in this repo

There is also a TypeScript mock server script:

- `scripts/mock-dcs.ts`

This script is a JSON-over-TCP mock and is useful for testing parts of the stack that speak that protocol, but it is not a DCS-BIOS multicast producer.


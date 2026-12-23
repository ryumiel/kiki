# kiki-headless

## Purpose

`kiki-headless` is the minimal binary wrapper around `kiki-runtime` for running
Kiki without the desktop shell. It initializes logging, builds
`RuntimeWiring`, starts the shared services, and keeps the process alive until
shutdown.

The entrypoint owns the Tokio runtime and acquires configuration custody before
starting flight services. The headless application lifecycle reserves startup
as one aggregate acquisition. It binds the control and HTTP listeners before
publishing readiness, then supervises synchronous wiring on a Tokio blocking
worker.

Ctrl+C closes admission immediately, including during startup. Quit observers
share one retirement operation, and a late startup result goes straight to
cleanup. On Windows the Ctrl+C receiver stays subscribed through stop and join
so repeated interrupts cannot terminate cleanup or reset the deadline. If the
five-second Quit wait expires before cleanup is confirmed, the binary logs the
failure and exits nonzero. Simulation uses its own async composition.

## Public Entry Point

- `src/main.rs` — headless process startup, runtime wiring, and Ctrl+C-driven
  shutdown.

## Error Boundary

- Interior runtime setup stays typed in `kiki-runtime`.
- `main()` returns `anyhow::Result<()>` at the process boundary because
  the headless binary only needs to log or print startup failure and exit
  cleanly. See [error-handling.md §3](../../docs/guidelines/error-handling.md).

## Quickstart

```powershell
cargo run -p kiki-headless
```

## Windows interrupt check

Run with the normal service ports free. Each child has a private console and
holds the telemetry consumer during shutdown. The test interrupts startup
and ready operation separately, then repeats Ctrl+C during the hold and checks
both release and timeout.

```powershell
cargo test -p kiki-headless --no-default-features windows_interrupt -- --ignored --nocapture
```

## Explicit macOS simulation

`--simulate ready` selects the device-free Core composition instead of `RuntimeWiring`.
It starts the existing authenticated command/state services and a simulated world/executor,
with no DCS sockets, audio devices, Vosk, gamepad, VR or Rio supervisor. The default features
and ordinary headless startup remain unchanged. `--no-default-features` now disables the
native runtime/speech features transitively.

Simulation binds and retains both required listeners before announcing readiness.
It supervises the control and HTTP server tasks; either task exiting unexpectedly
shuts down its sibling and returns a startup/runtime error instead of leaving a
partially available simulation running.

Export a nonblank `KIKI_IPC_TOKEN` in your shell for the test. Use an IPv4
loopback address (default `127.0.0.1`) and make sure the control WebSocket
and HTTP ports (defaults `7200` and `7201`) are free. From the repository
root, run:

```sh
cargo run -p kiki-headless --no-default-features -- --simulate ready
```

Supported scenarios are `ready`, `unavailable`, `stale`, `rejected`, and
`execution-timeout`.

## Related Docs

- [../kiki-runtime/README.md](../kiki-runtime/README.md)
- [../../docs/adr/headless-core-composition.md](../../docs/adr/headless-core-composition.md)

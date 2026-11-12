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
cleanup. The runtime retains the aggregate until stop and join finish. If the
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

See [the simulation runbook](../../rio/README.md#offline-macos-two-process-simulation)
for fixture tokens, scenario selection, two-process startup and bounded verification.

## Related Docs

- [../kiki-runtime/README.md](../kiki-runtime/README.md)
- [../../docs/adr/headless-core-composition.md](../../docs/adr/headless-core-composition.md)

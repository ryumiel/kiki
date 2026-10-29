# kiki-headless

## Purpose

`kiki-headless` is the minimal binary wrapper around `kiki-runtime` for running
Kiki without the desktop shell. It initializes logging, builds
`RuntimeWiring`, starts the shared services, and keeps the process alive until
shutdown.

The entrypoint owns the Tokio runtime. Normal wiring construction and service
startup run synchronously outside async execution because they block on the
runtime handle. Ctrl+C handling is registered before startup and retained, so a
signal received while services are starting triggers shutdown after startup
returns. The runtime stays alive through the async Ctrl+C wait and
synchronous shutdown; a signal-wait error still triggers shutdown and is returned
to the caller. Simulation runs as an async composition on the same owned runtime.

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

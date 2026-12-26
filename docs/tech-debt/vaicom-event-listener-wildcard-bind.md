# VAICOM Event Listener Wildcard Bind

## Affected Modules

- `crates/kiki-dcs/src/vaicom/events.rs`
- `crates/kiki-dcs/src/vaicom/state.rs`
- `crates/kiki-tools/src/live_test/repl.rs`

## Impact

The VAICOM state listener binds to loopback, but the VAICOM event listener binds to `0.0.0.0`.
The live-test REPL also binds the event port on all interfaces. This affects standalone
diagnostics. Core no longer starts the UDP event listener.

## Why It Exists

The VAICOM event listener predates the current loopback-default network policy. It has not yet been
folded into the same explicit bind-address configuration used by the rest of the runtime surfaces.

## Suggested Cleanup Direction

Make VAICOM state and event listeners share a config-driven bind policy. Default to loopback, and
require an explicit opt-in for wildcard binding if live DCS/VAICOM evidence shows it is necessary.

## Cleanup Trigger

When changing VAICOM listener startup, network configuration, or live VAICOM test tooling.

## Priority

Low

## Related Docs

- [VAICOM Comms Model](../arch/vaicom-comms-model.md)
- [Core-Rio IPC](../ipc/core-rio.md)
- [Runtime architecture](../arch/overview.md)

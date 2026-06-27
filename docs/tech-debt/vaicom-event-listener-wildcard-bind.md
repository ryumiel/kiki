# VAICOM Event Listener Wildcard Bind

## Affected Modules

- `crates/kiki-dcs/src/vaicom/events.rs`
- `crates/kiki-dcs/src/vaicom/state.rs`
- `crates/kiki-runtime/src/runtime/mod.rs`

## Impact

The VAICOM state listener binds to loopback, but the VAICOM event listener binds to `0.0.0.0`.
That leaves the event path with a broader network exposure posture than the state path and the
shared Core/Rio listener policy.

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
- [Operational Infrastructure Maturity](../roadmap/operational-infrastructure-maturity.md)

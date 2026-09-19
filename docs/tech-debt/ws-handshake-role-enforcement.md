# WS Handshake Role Enforcement

## Affected Modules

- `crates/kiki-runtime/src/runtime/ws_inbound.rs`

## Impact

The Core WS server accepts any `role` value in the handshake as long as the
auth token (if configured) is valid. A client could authenticate with
`role="core"` or an arbitrary string, which would leave `rio_connected` false
while still allowing further messages. This is a protocol correctness gap, not
a security issue — auth gating already prevents unauthenticated traffic.

## Why It Exists

The Core WS currently accepts connections from both the `agent` (rio) and DCS
test clients. Restricting to a fixed set of allowed roles requires coordinating
with `kiki-dcs` test client code and deciding on an explicit role registry.
This was deferred during the IPC auth token PR (#35) to keep scope focused on
authentication.

## Suggested Cleanup Direction

- Define an allowed-role enum (`agent`, `test-client`) and reject handshakes
  with unknown roles via `DispatchOutcome::Disconnect`.
- Log a warning for unrecognised roles before disconnecting.
- Update `kiki-dcs` test client to send a recognised role value.
- Note: The :7202 audio endpoint already enforces `role: "rio_audio"` as of
  [ADR-013](../adr/core-rio-audio-transport.md). The :7200 control endpoint still accepts any role value.

## Cleanup Trigger

When a second production client type connects to Core WS (beyond rio), or when
protocol strictness becomes a requirement for security certification.

## Priority

Low

## Related Docs

- [ADR-011: IPC Auth Token](../adr/ipc-authentication.md)
- [IPC Core-Rio protocol](../ipc/core-rio.md)

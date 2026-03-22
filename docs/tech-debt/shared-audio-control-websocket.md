# Shared Audio/Control WebSocket

## Affected Modules

- `crates/kiki-runtime` (`ws_connection.rs`, `ws_inbound.rs`)
- `rio` (`coordinator.ts`)

## Impact

Under concurrent `tool_request` + TTS audio, control message processing can delay
audio frame delivery by the duration of tool execution. Mitigated by the lock-free
mixer and Rio batching, but not eliminated. In the worst case a long-running tool
call blocks the single connection's read loop, causing audio frames to queue behind
it and arriving late to the CPAL output stream.

## Why It Exists

The original Core-Rio IPC used a single WebSocket connection for simplicity. When
audio was added to the protocol, it was routed over the same connection rather than
opening a dedicated second one. Separating the connections was deprioritized because
the lock-free mixer and Rio batching reduced the practical impact to an acceptable
level for the initial shipping target.

## Suggested Cleanup Direction

- Open a second dedicated WebSocket connection for audio frames (e.g. keep `:7200`
  for control/JSON and add a new port for binary PCM frames).
- Update `ws_connection.rs` and `ws_inbound.rs` to split the two read loops.
- Update `rio/coordinator.ts` to send audio frames on the dedicated connection.
- Remove the `isJsonBuffer()` heuristic (no longer needed when the connections are
  type-dedicated).

## Cleanup Trigger

If audio dropouts persist after the lock-free mixer and Rio batching are shipped, or
when adding higher-bandwidth audio features (multi-stream, higher sample rates).

## Priority

Medium

## Related Docs

- [Core-Rio IPC](../ipc/core-rio.md)
- [Audio and PTT](../arch/audio-and-ptt.md)

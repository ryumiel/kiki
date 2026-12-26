# DCS Lua Adapter Architecture

## Data Flow
The Core connects as a client to a DCS-hosted TCP server (default: `127.0.0.1:44100`). The DCS `KikiExport.lua` export script (`scripts/dcs/KikiExport.lua`) streams JSON-encoded payloads containing cockpit state.

1. **DCS**: `KikiExport.lua` collects data using `LoGet*` functions.

For an associated legacy F-14A/B state capture, Export also attempts the TID
main readout via `list_indication(4)`. The optional `f14_tid` block uses the
enclosing capture time. `available: false` means the indicator or its expected
five-child layout could not be read. A successful recognized navigation
layout, including the `GS`/`MC` and `GS`/`MD` speed readouts, includes
`input`, `left`, `right`, `extra_left`, and `extra_right` as
strings, including empty strings. The `track_br` and `track_aspect` booleans
record the presence of those labels without their values. A successful but
unrecognized or track layout omits the five strings. The raw TID tree and
track values are not transmitted. Core must establish the readout context
from compatible cockpit observations before interpreting these fields.
2. **TCP**: Data sent as newline-delimited JSON.
3. **Core**: `DcsLuaClient` delivers admitted Export state captures as typed `TelemetryPayload` values.
4. **WorldModel**: The runtime checks mission and player association before `update_from_export()` merges the snapshot.

## Key Decisions
- **TCP over UDP**: Used for reliability and bidirectional command support (though currently primarily used for telemetry).
- **JSON Format**: Simplifies extensibility compared to the bit-packed BIOS protocol.

## Non-obvious Constraints
- **Performance**: Excessive data collection in Lua can impact DCS frame rates. Payloads are tuned for minimal overhead.
- **Port**: Default is 44100.

## Failure Modes & Observability
- **Connection Loss**: Core detects socket closure and marks `dcs_lua` source as disconnected in `UnifiedState`.

## Observed producer sessions

[`crate::producer`](../producer.rs) implements the
[producer contract](../../../../contracts/dcs-producer.schema.json), bounded wire
queues/framing and one-use Core handshakes. `DcsLuaClient` validates the matching
snapshot and ordered controls, then `ProducerSession` admits only issued tuples.
Panel capture data is relayed through the owner connection after its issuance
updates, avoiding a race between independent control and UDP data arrivals.

`DcsEvent::Producer` carries typed control/lifecycle/capture/coverage events for
downstream mission reduction. It cannot be injected through legacy JSON.
Export waits for `PeerHello` before sending its welcome. A peer without a role
receives no telemetry. Protocol-marked packets never fall back to the command
response or lifecycle event parser.

Producer integer fields retain their raw JSON tokens until BigDecimal parses
them exactly. The adapter accepts integral decimal/exponent forms and rejects
fractions, negative nonzero values and values above the safe counter bound.
Digit-count/scale checks bound rescaling before integer tests or conversion.
Exact zero remains valid beyond the library's scale range by parsing its
coefficient separately. Only BigDecimal's `std` feature is enabled; legacy JSON
number parsing retains its existing behavior.

Capture deduplication is scoped to the issued registration, using a 1,024-sequence
window. At most one eleven-chunk frame per registered stream is assembled; mixed,
old and malformed chunks cannot complete a new frame. Revocation discards partial
assembly. Owner loss/gaps withdraw local admission. The runtime reducer owns Core
mission IDs and publication; Rio owns conversation history. Bound queued commands
retain their full expected Binding through the writer queue and compare it at
the first nonblocking transport write, serialized with observed invalidation.
Admitted player/end/loss observations withdraw that authority before event-queue
delivery. A Core-local observation barrier travels with typed events so an older
queued welcome cannot reopen a newer withdrawal; producer wire identities stay
unchanged.
Readiness waits and rejection reporting happen outside that short dispatch fence.
See [Core–Rio context](../../../../docs/ipc/core-rio.md#observed-mission-context).

The client requires an event channel with at least two slots: one for normal
events and one reserved before admission for terminal owner loss. The constructor
asserts this minimum immediately. Consumer backpressure can close a connection
without losing that ordered notification. A drop guard invalidates its writer and
reports loss even when the client future is cancelled. The writer runs as a
scoped future, so cancellation also releases the socket instead of detaching a
task.
Closing the event receiver stops the connection and reconnect loop even when
the peer is idle, releasing the reserved capacity so the receiver can finish
draining.

Observed session association is not guaranteed original native work-item
provenance. Radio can remain mission-scoped with unknown seat/audience.

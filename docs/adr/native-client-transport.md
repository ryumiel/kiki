# Native-client Transport

## Context

The first Rust/Tauri voice client and Rio run as one user on the same Mac. They
need ordered control and audio with bounded buffering. The transport must preserve
the ownership defined by [ADR-021](conversation-provider-and-core-simulation.md)
without coupling desktop devices to a provider transport.

## Decision

The retained same-Mac v2 compatibility profile uses one private
Unix-domain stream carrying NDJSON control and base64 PCM. This decision
owns that peer contract. The [native-client contract](../ipc/native-client.md) owns
framing, local access requirements, wire limits and shared lifecycle semantics.
The gateway and Rust client implementations own queue budgets, scheduling and
backpressure, with tests at those production boundaries. They document shared
semantics in the IPC owner when implementation establishes them.
Client transport can change independently of Rio's provider connection.

On macOS, **Connect / Recover** for the default local target and for a
previously saved local target attaches to the verified voice endpoint of a
same-account managed Rio. The Unix management socket identifies the service
and its voice endpoint. When no managed service is listening, the client
offers **Run General Rio** or connection to a configured Rio Host. Starting
an app-owned service requires the explicit launch action. See the
[local lifecycle contract](../ipc/rio-local-lifecycle.md) and
[v3 voice contract](../ipc/rio-voice-v3.md).

For the Go route, adopt the [Voice v4 candidate](../ipc/rio-voice-v4.md)
at the [coordinated client and server switch](https://github.com/ryumiel/kiki/issues/1429).
One WebSocket on the admitted stream preserves local ownership checks and
orders interruption with PCM. Sharing a binary layout across native clients
and the Character sender removes the need to encode those samples as JSON.
The management socket and private v2 compatibility stream keep their own framing.

The v2 compatibility profile supports one native protocol version shared by Rio
and the client. Update both peers together; reject mismatches before operation
admission with update guidance. No backward compatibility, version negotiation,
or fallback decoder is required. The IPC owner defines exact fields and version
values. Preserving DCS behavior on the updated pair does not imply old-wire support.

## Rationale

One ordered local stream avoids cross-socket ordering and keeps the first client
within the OS user boundary. Existing JSON tools and audio codecs are sufficient;
the first journey does not need network discovery or pairing infrastructure.
A single supported version lets paired local consumers evolve together without
maintaining old decoders or negotiation machinery.

## Rejected alternatives

- Separate control and media connections: add ordering and admission coordination
  without a measured need in the bounded local stream.
- LAN/WebSocket endpoint for the original v2 stream: adds network exposure and pairing requirements outside
  the first same-Mac client scope.
- Support old native protocol peers: adds maintenance without an independently
  released-client requirement; an explicit update error is sufficient.
- Bespoke v2 binary envelope: adds a codec before JSON framing has shown a practical
  limitation.

## Consequences

The [native-client schema](../../contracts/native-client.schema.json) and
[v2 profile](../../contracts/native-client-v2.json) implement mode reporting and
single-version admission. The [IPC owner](../ipc/native-client.md#conversation-mode-reporting)
defines attachment mode custody and loss behavior.
The [Rio boundary](../arch/rio-boundary.md) describes current Go service
startup and provider integration. Protected v3 clients negotiate optional
features separately from the retained v2 contract.

The v2 compatibility fixtures retain the private Unix voice stream and its
socket-path limits. The macOS managed client keeps Unix for management and
does not fall back to the fixture voice socket or to unverified TCP. An
independently running Rio survives client exit. The app manages the lifetime
of a child it starts through **Run General Rio**.

The former iPhone DCS and Fallon Training deployments used explicit numeric TCP.
Both activities now use the shared selection and protected Go connection. The
[remote-client guide](../ipc/remote-client.md#dcs-and-fallon-on-a-paired-rio-host)
owns client attachment and activity startup.

The v2 gateway and Rust peer bound buffering and keep End responsive. The
[IPC owner](../ipc/native-client.md) records queue limits and timeouts.
Contract fixtures, Rio gateway tests and Rust worker socket tests provide
software evidence. The
[native-client qualification record](../specs/native-client-voice-session.md#qualification-record-2026-10-05)
records offline actual-peer integration and a passed scoped same-Mac journey
using built-in devices and simulated Core. Its evidence covers that setup.
Windows/DCS, network operation, headsets, echo handling and acoustic timing
require their own qualification. The [remote deployment decision](remote-client-deployment.md)
defines the network adapter and distinguishes v2 TCP from protected v3.

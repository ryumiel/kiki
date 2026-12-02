# Native-client Transport

## Context

The first Rust/Tauri voice client and Rio run as one user on the same Mac. They
need ordered control and audio with bounded buffering. The transport must preserve
the ownership defined by [ADR-021](conversation-provider-and-core-simulation.md)
without coupling desktop devices to a provider transport.

## Decision

The first same-Mac client and its TypeScript v2 gateway use one private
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

The General contract update supports one native protocol version shared by Rio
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
- LAN/WebSocket endpoint: adds network exposure and pairing requirements outside
  the first same-Mac client scope.
- Support old native protocol peers: adds maintenance without an independently
  released-client requirement; an explicit update error is sufficient.
- Bespoke binary envelope: adds a codec before JSON framing has shown a practical
  limitation.

## Consequences

The [native-client schema](../../contracts/native-client.schema.json) and
[v2 profile](../../contracts/native-client-v2.json) implement mode reporting and
single-version admission. The [IPC owner](../ipc/native-client.md#conversation-mode-reporting)
defines attachment mode custody and loss behavior.
[Rio composition](../../rio/architecture.md#minimal-native-composition) owns
v2 startup selection and provider integration. That service defaults to DCS and
supports explicitly selected native General startup. The
[desktop client](../../desktop/README.md#rio-client-mode) presents Rio's
authoritative mode, applicable Core-action readiness and explicit recovery.
Desktop protocol peer fixtures provide consumer software evidence; joined
General integration and physical qualification remain separate.

The v2 compatibility fixtures retain the private Unix voice stream and its
socket-path limits. The macOS managed client keeps Unix for management and
does not fall back to the fixture voice socket or to unverified TCP. An
independently running Rio survives client exit. The app manages the lifetime
of a child it starts through **Run General Rio**.

Existing iPhone DCS and Fallon Training hosts retain their TypeScript gateway
and explicit numeric TCP connection until each mode moves to protected v3.
The [remote-client guide](../ipc/remote-client.md#legacy-iphone-tcp-compatibility)
owns host restart, client attachment and Start for these deployments.

The v2 gateway and Rust peer bound buffering and keep End responsive. The
[IPC owner](../ipc/native-client.md) records queue limits and timeouts.
Contract fixtures, Rio gateway tests and Rust worker socket tests provide
software evidence. The
[native-client qualification record](../specs/native-client-voice-session.md#qualification-record-2026-10-05)
records offline actual-peer integration and a passed scoped same-Mac journey
using built-in devices and simulated Core. Its evidence covers that setup.
Windows/DCS, network operation, headsets, echo handling and acoustic timing
require their own qualification. The [remote deployment decision](remote-client-deployment.md)
defines the network adapter and its access rules for v2 TCP clients.

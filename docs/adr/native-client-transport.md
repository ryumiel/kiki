# Native-client Transport

## Context

The first Rust/Tauri voice client and Rio run as one user on the same Mac. They
need ordered control and audio with bounded buffering. The transport must preserve
the ownership defined by [ADR-021](conversation-provider-and-core-simulation.md)
without coupling desktop devices to a provider transport.

## Decision

Use one ordered [Voice v4 WebSocket](../ipc/rio-voice-v4.md) for native
client control and binary PCM. Keep management separate. The
[native client guide](../ipc/native-client.md) owns device and WebView
semantics. Client transport can evolve independently of Rio's provider connection.

On macOS, **Connect / Recover** for the default local target and for a
previously saved local target attaches to the verified voice endpoint of a
same-account managed Rio. The Unix management socket identifies the service
and its voice endpoint. When no managed service is listening, the client
offers **Run General Rio** or connection to a configured Rio Host. Starting
an app-owned service requires the explicit launch action. See the
[local lifecycle contract](../ipc/rio-local-lifecycle.md) and
[v4 voice contract](../ipc/rio-voice-v4.md).

For the Go route, one WebSocket on the admitted stream preserves local ownership checks and
orders interruption with PCM. Sharing a binary layout across native clients
and the Character sender removes the need to encode those samples as JSON.
Reject earlier addresses and wire versions before operation admission.
Only the exact saved default local path aliases managed discovery. Rewriting
an arbitrary TCP address would bypass explicit route and trust selection.

## Rationale

One ordered stream avoids cross-socket coordination. A single wire version
keeps admission and recovery consistent across managed, supervised, explicit
loopback and paired connections. Each route keeps its own access checks.

## Rejected alternatives

- Separate control and media connections: add ordering and admission coordination
  without a measured need in the bounded local stream.
- Support old native protocol peers: adds maintenance without an independently
  released-client requirement; an explicit update error is sufficient.
- Keep a separate Unix or plaintext TCP audio profile: duplicates framing,
  media admission and recovery for peers that have moved to Voice v4.

## Consequences

The [IPC owner](../ipc/native-client.md#conversation-mode-reporting) defines
mode custody and loss behavior. The [Rio boundary](../arch/rio-boundary.md)
describes current Go service startup and provider integration.
The macOS client uses Unix only for management. An independently running Rio
survives client exit. The app manages the lifetime
of a child it starts through **Run General Rio**.

The former iPhone DCS and Fallon Training deployments used explicit numeric TCP.
Both activities now use the shared selection and protected Go connection. The
[remote-client guide](../ipc/remote-client.md#dcs-and-fallon-on-a-paired-rio-host)
owns client attachment and activity startup.

The historical [native-client qualification record](../specs/native-client-voice-session.md#qualification-record-2026-10-05)
records offline actual-peer integration and a passed scoped same-Mac journey
using built-in devices and simulated Core. Its evidence covers that setup.
Windows/DCS, network operation, headsets, echo handling and acoustic timing
require their own qualification. The [remote deployment decision](remote-client-deployment.md)
defines paired deployment and access requirements.

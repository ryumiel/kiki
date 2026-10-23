# Native-client Transport

## Context

The first Rust/Tauri voice client and Rio run as one user on the same Mac. They
need ordered control and audio with bounded buffering. The transport must preserve
the ownership defined by [ADR-021](conversation-provider-and-core-simulation.md)
without coupling desktop devices to a provider transport.

## Decision

Use one private Unix-domain stream carrying NDJSON control and base64 PCM for the
first same-Mac client. The [native-client contract](../ipc/native-client.md) owns
framing, local access requirements, wire limits and shared lifecycle semantics.
The gateway and Rust client implementations own queue budgets, scheduling and
backpressure, with tests at those production boundaries. They document shared
semantics in the IPC owner when implementation establishes them.
Client transport can change independently of Rio's provider connection.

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
startup selection and provider integration; production defaults to DCS and
supports explicitly selected native General startup. The
[desktop client](../../desktop/README.md#rio-client-mode) presents Rio's
authoritative mode, applicable Core-action readiness and explicit recovery.
Desktop protocol peer fixtures provide consumer software evidence; joined
General integration and physical qualification remain separate.

Both consumers must enforce the same contract, including macOS socket path
limits. Both must bound buffering and keep End responsive. The Rio gateway now
owns a private exclusive socket and bounded FIFO writer; its queue sizes and
timeouts are recorded in the [IPC owner](../ipc/native-client.md). The Rust
desktop client now implements the private stream, bounded writer and deadlines,
and prompt local End revocation. Contract fixtures, Rio gateway tests and Rust
worker socket tests provide software evidence. The
[native-client qualification record](../specs/native-client-voice-session.md#qualification-record-2026-10-05)
records offline actual-peer integration and a passed scoped same-Mac journey
using built-in devices and simulated Core. Broader physical qualification,
Windows/DCS and network operation, headset/echo handling and acoustic timing
remain unqualified. Windows or remote clients require explicit transport decisions before the
affected implementation. The [remote deployment decision](remote-client-deployment.md)
reuses the v2 application protocol with a network adapter and explicit access
rules; it does not carry Unix-socket filesystem trust onto the network.

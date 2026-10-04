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

## Rationale

One ordered local stream avoids cross-socket ordering and keeps the first client
within the OS user boundary. Existing JSON tools and audio codecs are sufficient;
the first journey does not need network discovery or pairing infrastructure.

## Rejected alternatives

- Separate control and media connections: add ordering and admission coordination
  without a measured need in the bounded local stream.
- LAN/WebSocket endpoint: adds network exposure and pairing requirements outside
  the first same-Mac client scope.
- Bespoke binary envelope: adds a codec before JSON framing has shown a practical
  limitation.

## Consequences

Both consumers must enforce the same contract, including macOS socket path
limits. Both must bound buffering and keep End responsive. The Rio gateway now
owns a private exclusive socket and bounded FIFO writer; its queue sizes and
timeouts are recorded in the [IPC owner](../ipc/native-client.md). The Rust
desktop client now implements the private stream, bounded writer and deadlines,
and prompt local End revocation. Contract fixtures, Rio gateway tests and Rust
worker socket tests provide software evidence; actual client-to-gateway
integration and physical-device qualification remain pending. Windows or remote
clients require their own transport decision before implementation.

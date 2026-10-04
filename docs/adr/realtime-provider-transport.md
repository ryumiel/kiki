# Realtime Provider Transport

## Context

Rio owns the provider session and credentials under
[ADR-021](conversation-provider-and-core-simulation.md). The first direct OpenAI
adapter needs a transport without moving conversation control into the desktop.
Node/TypeScript Rio already uses a WebSocket dependency.

## Decision

Use a Rio-owned direct WebSocket connection for the first OpenAI adapter. Keep
provider wire events, credentials and media inside that adapter. Native WebRTC
remains an option when a demonstrated compatibility or media requirement
justifies it; the first adapter requires no native worker or alternate transport
framework. The client-to-Rio transport is independent.

## Rationale

Reusing Rio's existing dependency minimizes new transport infrastructure. It is
not a claim that WebSocket is faster or more reliable than WebRTC. Direct access
through the intended personal authentication route is accepted as feasible. The
[Rio connection recipe](../../rio/README.md#personal-route-credential-recipe)
has local fake integration evidence; live qualification remains separate.

## Rejected alternatives

- Require a native WebRTC worker immediately: introduces a process and lifecycle
  boundary before a concrete transport requirement justifies it.
- Route through a desktop-owned provider connection: couples device clients to
  provider credentials and session integration.
- Automatic transport fallback: risks replay and ambiguous recovery before the
  first adapter's explicit lifecycle is qualified.

## Consequences

The direct adapter is implemented with local fake HTTP/WebSocket and private-file
qualification. Live credential compatibility and provider behavior remain pending
before claiming a working live route.

Changing provider transport does not require changing the client wire contract
or Core authority. Provider-specific behavior remains owned by
[Rio architecture](../../rio/architecture.md).

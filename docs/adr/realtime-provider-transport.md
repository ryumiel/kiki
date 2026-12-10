# Realtime Provider Transport

## Context

Rio owns the provider session and credentials under
[ADR-021](conversation-provider-and-core-simulation.md). The first direct OpenAI
adapter needs a transport without moving conversation control into the desktop.
The original TypeScript Rio host already used a WebSocket dependency.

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
[Go Rio personal route](../../kiki-rio/README.md#openai-personal-route)
has local fake integration evidence; live qualification remains separate.

## Rejected alternatives

- Require a native WebRTC worker immediately: introduces a process and lifecycle
  boundary before a concrete transport requirement justifies it.
- Route through a desktop-owned provider connection: couples device clients to
  provider credentials and session integration.
- Automatic transport fallback: risks replay and ambiguous recovery before the
  first adapter's explicit lifecycle is qualified.

## Consequences

The direct adapter has local fake HTTP/WebSocket and private-file qualification
plus a bounded live compatibility pass for the selected `openai-personal` route
and `gpt-realtime-2.1` / `marin` / `en` / `ptt` profile. The
[historical Rio probe record](https://github.com/ryumiel/kiki/blob/13d9c8026c0ac7c19279d824a5d889c29000d86e/rio/README.md#live-openai-compatibility-probe) owns the
tested source revision and evidence for synthetic tool/result continuation,
discarded audio, cancellation, reconciliation and disconnect. That result does
not qualify other revisions, profiles or credential routes, physical playback,
acoustic timing or live DCS behavior. The
[native-client qualification record](../specs/native-client-voice-session.md#qualification-record-2026-10-05)
owns the separate device observations and remaining unqualified scenarios.

Changing provider transport does not require changing the client wire contract
or Core authority. Provider-specific behavior remains owned by
[Rio boundary](../arch/rio-boundary.md).

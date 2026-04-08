# Provider-Backed Realtime Voice Path Roadmap

> **Status:** Active follow-through
> **Affected areas:** `rio/src/livekit/`, `rio/src/index.ts`, `desktop/`, `crates/kiki-runtime/`

## Goal

Establish a durable provider-backed realtime voice path for Rio that can handle
speech input, audio output, and tool-calling without weakening the current Core contracts or the
local fast lane.

## Why This Is A Roadmap Item

This capability crosses desktop audio transport, agent orchestration, provider session handling,
tool execution, and operator-facing observability. A real provider-backed voice path already
exists for xAI Realtime, but it is still provider-specific, only partially reflected in the docs,
and not yet generalized into a clearly owned transport strategy.

## Current Status

The current implementation already covers substantial groundwork:

- Rio has a real xAI Realtime client with session configuration, transcript events,
  audio response handling, function-call handling, response lifecycle guards, and channel-context
  prompt updates
- desktop/runtime audio already reaches the agent over the dedicated audio WebSocket documented in
  [../ipc/desktop-rio-audio.md](../ipc/desktop-rio-audio.md)
- xAI model and voice are configurable through runtime settings and environment injection
- there is existing test coverage for xAI session behavior and xAI-backed intent paths

What is still incomplete or misleading:

- the LiveKit-specific client is still only a stub — 29 lines of no-op code that logs "LiveKit
  status connected" without performing real session, room, token, or track handling. `xai-realtime.ts`
  is 554 lines of real, active code; `client.ts` is 29 lines and a pure stub.
- `rio/src/livekit/` contains both real xAI code and placeholder LiveKit code, so the ownership
  boundary is not yet clean
- current docs still blur together LiveKit intent, xAI Realtime reality, and the broader provider
  transport story
- the xAI tool surface is not yet a full mirror of the agent handler surface. The tool catalog
  hard-codes 12 of 225 COMMS intents and 0 of 22 Jester intents. `execute_jester` is handled in
  the callback but is never registered as a tool.
- the xAI Realtime WebSocket now reconnects automatically with exponential backoff (3 s base,
  1.5× multiplier, 30 s cap), matching the `RioCoordinator` and `CoreStateClient` patterns.
  Fatal-error classification has landed: handshake 400/401/403/410 and fatal WebSocket close codes
  (1002/1003/1007/1009/1010) abandon the reconnect loop and surface a distinct pilot message
  ("Voice AI connection failed. Check API key and restart Rio."). Follow-up work remains for
  jitter and stability gating before backoff reset.
- the stale checklist enum includes `"taxi"` and `"shutdown"` which do not exist in the
  `CHECKLIST_INTENTS` contract (only `startup`, `takeoff`, `landing`, and `refuel` are defined).
  The enum uses unprefixed IDs (e.g., `"startup"`) while the contract uses the `CHK.` prefix
  (e.g., `CHK.STARTUP`). The handler converts via `CHK.${id.toUpperCase()}`, which works for
  the four valid types. However, `"taxi"` and `"shutdown"` convert to `CHK.TAXI` and
  `CHK.SHUTDOWN` — neither of which exist in the contract — causing those invocations to fail
  at runtime.

## Pilot-Visible Outcomes

When this roadmap item closes:

- pilots can use a provider-backed conversational path for realtime speech input and response audio
- the provider path can trigger the same Core-owned tool flows as the rest of the system
- model or voice selection is configurable without code edits
- failures in the provider path are observable and do not compromise the local low-latency lane

## Technical Enablers

- a clearly named and owned provider-transport layer instead of the current mix of xAI Realtime
  implementation plus LiveKit placeholder surface
- explicit provider session lifecycle handling, health reporting, and reconnect behavior
- parity review between the realtime tool catalog and the coordinator's supported handler surface
- documentation that clearly separates the local lane, the current xAI-backed provider path, and
  any future LiveKit or other provider transport
- reconnection with exponential backoff for the provider WebSocket, matching the pattern already
  used by CoreStateClient

## Key Risks / Unknowns

- the current directory and config naming can hide the difference between implemented xAI behavior
  and still-planned LiveKit transport
- provider abstraction may be over-designed unless the project is certain it wants more than the
  current xAI-specific path
- full tool parity and safe failure handling need validation before the provider path can be
  treated as complete rather than an augmentation path
- DCS World sessions last hours; network interruptions during a session will permanently disable
  the provider voice path without reconnection handling

## Dependencies

- [../../rio/README.md](../../rio/README.md)
- [../ipc/desktop-rio-audio.md](../ipc/desktop-rio-audio.md)
- [../ipc/core-rio.md](../ipc/core-rio.md)
- [../arch/rio-boundary.md](../arch/rio-boundary.md)
- [../../contracts/tool-request.schema.json](../../contracts/tool-request.schema.json)
- [../../contracts/tool-response.schema.json](../../contracts/tool-response.schema.json)

## Exit Criteria

- the intended provider-backed realtime path is explicitly defined and matches the implementation
- transcript, audio-response, and provider health behavior are documented and observable
- operator-configurable model or voice settings exist without code edits
- the realtime tool catalog covers the intended supported handler surface or explicitly documents
  any intentional gaps
- owning docs are updated so this roadmap item no longer carries durable implementation detail
- ~~the provider transport reconnects automatically with backoff after transient failures~~ ✅ met

## Non-Goals

- replacing the current reliable local/runtime path before parity is proven
- storing SDK experiments, sample code, or provider protocol dumps in the roadmap
- redefining Core contracts around a provider-specific API shape

## Closeout Rule

When this roadmap item is complete, move durable behavior and operating guidance into
[../../rio/README.md](../../rio/README.md), [../ipc/desktop-rio-audio.md](../ipc/desktop-rio-audio.md),
and [../arch/rio-boundary.md](../arch/rio-boundary.md), then delete or reduce
this file so it only reflects any still-open provider follow-up work.

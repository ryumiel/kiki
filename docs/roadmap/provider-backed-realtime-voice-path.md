# Provider-Backed Realtime Voice Path Roadmap

> **Status:** Active follow-through
> **Affected areas:** `rio/src/realtime/`, `rio/src/index.ts`, `desktop/`, `crates/kiki-runtime/`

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

The macOS preparation foundation provides provider-independent conversation control,
a Grok adapter retaining existing connection/media configuration, a deterministic native-media
test double, and a shared validated COMMS tool subset. An explicit headless simulation runs
real Core validation against simulated state/execution without DCS, Vosk or device hardware.
The authenticated two-process loopback harness exercises execution, rejection, duplicate
suppression, timeouts, uncertain outcomes, reconnect/resync and provider replacement.

Durable behavior and commands are owned by [Rio architecture](../../rio/architecture.md),
[Rio README](../../rio/README.md) and [Core-Rio IPC](../ipc/core-rio.md).
This roadmap remains active for actual tool-capable Airbridge integration and live-provider,
Windows/DCS hardware and real-network qualification. The existing Airbridge experiment is
account/model/condition-specific evidence; it does not remove those qualification needs.

## Pilot-Visible Outcomes

When this roadmap item closes:

- pilots can use a provider-backed conversational path for realtime speech input and response audio
- the provider path can trigger the same Core-owned tool flows as the rest of the system
- model or voice selection is configurable without code edits
- failures in the provider path are observable and do not compromise the local low-latency lane

## Remaining Technical Enablers

- Agree a tool-capable Airbridge transport implementing the tested Kiki provider boundary.
- With explicit live authorization, qualify native voice through Rio and simulated Core first.
- Qualify credential renewal, interruption, playback and reconnect behavior on the native endpoint.
- Qualify distributed Windows/Core/DCS deployment with authenticated protected transport.
- Expand supported tool coverage only after confirming handlers and correlated execution results.

## Key Risks / Unknowns

- The deterministic native adapter does not prove production Airbridge or OpenAI behavior.
- The current Airbridge transport rejects tool/function events and cannot be treated as integrated.
- Loopback evidence does not establish LAN, firewall, Windows or device behavior.
- Full COMMS/Jester parity remains outside the preparation scope.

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

## Non-Goals

- replacing the current reliable local/runtime path before parity is proven
- storing SDK experiments, sample code, or provider protocol dumps in the roadmap
- redefining Core contracts around a provider-specific API shape

## Closeout Rule

When this roadmap item is complete, move durable behavior and operating guidance into
[../../rio/README.md](../../rio/README.md), [../ipc/desktop-rio-audio.md](../ipc/desktop-rio-audio.md),
and [../arch/rio-boundary.md](../arch/rio-boundary.md), then delete or reduce
this file so it only reflects any still-open provider follow-up work.

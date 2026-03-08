# LiveKit Voice Agent Roadmap

> **Status:** Planned
> **Owner area:** `rio/src/livekit/`
> **Current implementation surface:** partial/stub integration in `rio/src/livekit/`

## Goal

Add a provider-backed realtime voice path to the Agent Service that can support speech input,
audio output, and tool-calling without weakening the current Core contracts or desktop/runtime
audio path.

## Why This Is A Roadmap Item

- The current `rio/src/livekit/` surface is not yet a complete production path.
- Provider-specific realtime behavior should be staged behind an explicit milestone rather than
  leaking sketches and experiments into architecture docs.
- Tool execution, transcript handling, and audio transport must remain aligned with the canonical
  Core-Agent and desktop-audio boundaries.

## Workstreams

### 1. Text and Tool-Calling Foundation

- validate session configuration, prompts, and function-calling without depending on full audio
  capture first
- keep Core tool execution semantics aligned with [../ipc/core-agent.md](../ipc/core-agent.md)
  and [../../contracts/tool-request.schema.json](../../contracts/tool-request.schema.json)

### 2. Realtime Session Transport

- establish connection lifecycle, authentication, event handling, and reconnect behavior for the
  provider-backed realtime path
- expose enough health state that desktop/runtime surfaces can tell whether the realtime path is
  healthy, degraded, or unavailable

### 3. Audio Input and Output

- wire pilot audio uplink and response audio downlink into the realtime session model
- support model and voice selection without embedding provider-specific assumptions in the rest of
  the runtime
- keep latency, fallback behavior, and failure modes explicit

### 4. Runtime Integration and Operability

- align settings, observability, and troubleshooting with the existing runtime and agent docs
- ensure the new path can be reasoned about from [../../rio/README.md](../../rio/README.md),
  [../ipc/desktop-agent-audio.md](../ipc/desktop-agent-audio.md), and
  [../arch/agent-service-boundary.md](../arch/agent-service-boundary.md)

## Dependencies

- [../../rio/README.md](../../rio/README.md)
- [../ipc/desktop-agent-audio.md](../ipc/desktop-agent-audio.md)
- [../ipc/core-agent.md](../ipc/core-agent.md)
- [../arch/agent-service-boundary.md](../arch/agent-service-boundary.md)
- [../../contracts/tool-request.schema.json](../../contracts/tool-request.schema.json)
- [../../contracts/tool-response.schema.json](../../contracts/tool-response.schema.json)

## Exit Criteria

- the Agent Service can complete real tool-calling flows over the realtime path
- transcript and audio-response behavior are observable and documented
- operator-configurable model or voice settings exist without code edits
- owning docs are updated so the roadmap doc no longer carries implementation detail

## Non-Goals

- replacing the current reliable local/runtime path before parity is proven
- storing SDK experiments, sample code, or provider-specific protocol dumps in the roadmap
- redefining Core contracts around a provider-specific API shape

## Closeout Rule

When this milestone is complete, move durable behavior and operating guidance into
[../../rio/README.md](../../rio/README.md), [../ipc/desktop-agent-audio.md](../ipc/desktop-agent-audio.md),
and [../arch/agent-service-boundary.md](../arch/agent-service-boundary.md), then reduce this file
to active follow-up work or remove it entirely.

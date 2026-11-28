# Provider-Backed Realtime Voice Path Roadmap

> **Status:** Active follow-through
> **Affected areas:** Rio conversation/providers, native clients, runtime composition and client contracts

## Goal

Establish a durable provider-backed realtime voice path for Rio that can handle
speech input, audio output, and tool-calling without weakening the current Core contracts or the
local fast lane.

## Why This Is A Roadmap Item

This capability crosses native audio, Rio orchestration, provider sessions, Core tools
and operator-facing observability. The existing Grok path supplies a working baseline.
[ADR-021](../adr/conversation-provider-and-core-simulation.md) assigns the new OpenAI
provider session directly to Rio and selects Kiki's existing Rust/Tauri desktop
as the first native client for devices and presentation. Airbridge is not a
delivery dependency.
The shipped same-Mac composition implements that boundary while retaining existing local behavior.

## Migration to the shared client protocol

Use the existing provider paths as the behavioral baseline. The
[Kiki Rio delivery roadmap](kiki-rio.md) sets the order for migrating clients and the criteria for switching the
default. The keyless loopback test verifies audio transport. Live sessions
with Grok and OpenAI still need qualification.

## Current Status

The macOS preparation foundation provides provider-independent conversation control,
a Grok adapter retaining existing connection/media configuration, a deterministic native-media
test double, and a shared validated COMMS tool subset. An explicit headless simulation runs
real Core validation against simulated state/execution without DCS, Vosk or device hardware.
The authenticated two-process loopback harness exercises execution, rejection, duplicate
suppression, timeouts, uncertain outcomes, reconnect/resync and provider replacement.

Rio-owned direct OpenAI WebSocket integration, the private native gateway,
independent Rust/Tauri desktop client mode, admitted local PTT, measured playback,
bounded observed outcomes and explicit native media ownership are shipped.
Offline actual-peer verification exercises the Rust client, production Rio and
simulated Core. The scoped first-Mac physical journey passed with built-in devices,
a corroborated simulated Core action, End/fresh Start and ordinary GUI quit leaving
external Rio/Core alive. The bounded live adapter exchange also passed with
synthetic input/result and discarded audio.

Durable behavior and commands are owned by [Rio architecture](../../rio/architecture.md),
[Rio README](../../rio/README.md) and [Core-Rio IPC](../ipc/core-rio.md).
The [native-client spec's qualification record](../specs/native-client-voice-session.md#qualification-record-2026-10-05)
owns physical observations and limits. Scoped success does not establish complete
NC-01–NC-08 qualification. Protected Mac↔Windows Core/DCS operation, real DCS effects,
sustained use, device recovery and declared platform parity remain follow-through.
Arbitrary-network behavior, Windows OpenAI support, broader headset/echo handling
and acoustic latency distributions are not established by the current evidence.

## Pilot-Visible Outcomes

When this roadmap item closes:

- pilots can use a provider-backed conversational path for realtime speech input and response audio
- the provider path can trigger the same Core-owned tool flows as the rest of the system
- model or voice selection is configurable without code edits
- failures in the provider path are observable and do not compromise the local low-latency lane

## Technical Enablers

The [platform roadmap](pluggable-platform-architecture.md) identifies Mac-local
General and the first local naval Radio Training drill as qualified. Remote iOS
client access is the next voice delivery. The following order applies within
remaining DCS/provider qualification; it does not reopen the completed local
General or Training deliveries:

1. Qualify Mac Rio/client with Windows Core/DCS over protected existing control/state
   surfaces, including external Rio ownership, resync and truthful real DCS execution
   results. Raw DCS relay and general extension extraction are not dependencies.
2. Qualify sustained use, aviation speech, credential renewal/revocation, reconnect,
   device changes and recovery on declared targets. Existing software fault tests
   provide a starting point, not physical qualification of every safeguard.
3. Establish declared platform parity, including Windows headset/client integration
   where needed. Prove Windows OpenAI parity before switching its default.
4. Expand the realtime tool catalog only with verified handlers and correlated results;
   full COMMS/Jester parity is outside the initial native-client scope.

The [local client contract](../ipc/native-client.md) fixes a private same-Mac
connection and bounded v2 behavior. Preserve the initial profile owned by
[Rio policy](../../rio/src/conversation/policy.ts); no model migration is implied.
Do not add LAN client discovery, dynamic negotiation, durable history or a native
worker without a demonstrated requirement. Native WebRTC remains an alternative
triggered by concrete compatibility or media evidence. Broader headset/echo and
acoustic characterization remain explicit, non-gating limits of the first-Mac
baseline; they are not prerequisites to recognizing that scoped delivery.

## Key Risks / Unknowns

- The scoped built-in-device journey does not qualify sustained operation, device
  recovery, credential renewal/revocation or every lifecycle/failure safeguard.
- Offline actual-peer and same-Mac physical evidence do not establish protected
  Mac↔Windows Core/DCS deployment, real DCS effects, LAN/firewall or arbitrary-network
  behavior. Windows OpenAI support remains unqualified.
- Software rendered-sample accounting does not measure acoustic last-sample timing
  or latency distributions. Built-in speakers do not qualify headset or echo handling.
- A future native WebRTC peer must expose external audio and complete tool events;
  transport choice alone proves neither downstream echo handling nor heard-audio accounting.
- Expanded tool coverage requires verified handlers and correlated results.

## Dependencies

- [../../rio/README.md](../../rio/README.md)
- [../ipc/desktop-rio-audio.md](../ipc/desktop-rio-audio.md)
- [../ipc/core-rio.md](../ipc/core-rio.md)
- [../arch/rio-boundary.md](../arch/rio-boundary.md)
- [../../contracts/tool-request.schema.json](../../contracts/tool-request.schema.json)
- [../../contracts/tool-response.schema.json](../../contracts/tool-response.schema.json)

## Exit Criteria

The same-Mac implementation and scoped physical baseline are delivered. Closing
this active follow-through requires:

- protected Mac Rio/client ↔ Windows Core/DCS operation with truthful real DCS effects
- sustained use, aviation speech, credential lifecycle, reconnect and device recovery
  qualification on declared targets, with remaining native-client acceptance gaps explicit
- platform-specific OpenAI availability and parity evidence before any Windows default change,
  while preserving existing Windows/local/Grok behavior
- operator-configurable model or voice settings available without code edits
- the intended supported realtime tool surface verified, or intentional gaps documented
- owning docs updated with results and limitations so this roadmap continues to hold only
  remaining planning direction

Broader headset/echo and acoustic characterization may follow where relevant;
these remain explicit non-gating limitations rather than new closeout requirements.

## Non-Goals

- replacing the current reliable local/runtime path before parity is proven
- storing SDK experiments, sample code, or provider protocol dumps in the roadmap
- redefining Core contracts around a provider-specific API shape

## Closeout Rule

When this roadmap item is complete, move durable behavior and operating guidance into
[../../rio/README.md](../../rio/README.md), [../ipc/desktop-rio-audio.md](../ipc/desktop-rio-audio.md),
[../specs/native-client-voice-session.md](../specs/native-client-voice-session.md),
and [../arch/rio-boundary.md](../arch/rio-boundary.md), then delete or reduce
this file so it only reflects any still-open provider follow-up work.

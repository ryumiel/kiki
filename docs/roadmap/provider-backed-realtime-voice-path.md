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
Delivery must implement that boundary without weakening existing local behavior.

## Current Status

The macOS preparation foundation provides provider-independent conversation control,
a Grok adapter retaining existing connection/media configuration, a deterministic native-media
test double, and a shared validated COMMS tool subset. An explicit headless simulation runs
real Core validation against simulated state/execution without DCS, Vosk or device hardware.
The authenticated two-process loopback harness exercises execution, rejection, duplicate
suppression, timeouts, uncertain outcomes, reconnect/resync and provider replacement.

Durable behavior and commands are owned by [Rio architecture](../../rio/architecture.md),
[Rio README](../../rio/README.md) and [Core-Rio IPC](../ipc/core-rio.md).
Direct OpenAI integration, native-client admission/playback and the bounded outcome ledger
have offline implementation evidence. Accepted client behavior lives in the
[native-client spec](../specs/native-client-voice-session.md). Direct intended personal
authentication is accepted as feasible. After two tool-stage failures, the third
authorized live adapter probe passed with synthetic input/result and discarded
audio. Four physical client journeys include two failures, jitter/crackling in the
third and an operator-reported smooth reply in the fourth, with simulated Core
actions corroborated in the latter two. The fourth also observed fresh Start/End
and normal GUI quit leaving external services alive. Full physical qualification,
DCS execution, acoustic latency, headset and echo handling remain unqualified.
The scoped first-Mac journey passed; review and publication remain pending.
The operator's 2026-10-06 scope decision excludes acoustic timing, the broader fault
campaign and separate headset/echo qualification from #306 acceptance gates. The
[spec qualification record](../specs/native-client-voice-session.md#qualification-record-2026-10-05)
owns the evidence and non-gating limitations. Existing offline evidence does not
establish live-provider, Windows/DCS hardware or real-network behavior.

## Pilot-Visible Outcomes

When this roadmap item closes:

- pilots can use a provider-backed conversational path for realtime speech input and response audio
- the provider path can trigger the same Core-owned tool flows as the rest of the system
- model or voice selection is configurable without code edits
- failures in the provider path are observable and do not compromise the local low-latency lane

## Technical Enablers

These enablers are ordered by delivery dependencies.

1. Implement the first provider adapter with direct WebSocket using Rio's existing
   dependency. Qualify the selected personal credential/connect recipe, external
   audio I/O, tools/results, interruption and bounded close. Native WebRTC is a
   future alternative triggered by concrete compatibility or media evidence.
2. Deliver the selected OpenAI adapter against simulated Core through the existing shared
   tool path. Verify executed/rejected/unknown outcomes, duplicates, stale proposals and
   replacement without replay. Preserve the initial profile owned by
   [Rio policy](../../rio/src/conversation/policy.ts); no model migration is implied.
3. Separate desktop client mode from local-runtime bootstrap and supervision. Reuse
   Kiki's Rust device/audio layer and Tauri frontend where suitable; the client must
   attach to Rio without local Core startup. Deliver the journey on one Mac with
   separately launched simulated Core: visible session controls, authenticated attachment,
   readiness, Start/PTT, actual playback, interruption, End and fresh Start. Implement the registered
   [local client contract](../ipc/native-client.md) and its finite bounds; add the
   bounded in-memory result cache. Qualify
   a real voice/tool round trip with separate live authorization.
4. Qualify Mac Rio/client with Windows Core/DCS over protected existing control/state
   surfaces, including external Rio ownership, resync and truthful execution results.
   Raw DCS relay and general extension extraction are not dependencies.
5. Qualify sustained use, aviation speech, device changes and recovery. Add Windows
   headset/client integration where needed. Declare OpenAI availability per platform;
   prove Windows parity before switching its default, not before the first Mac client.

The local client contract fixes a private same-Mac connection and bounded v1
behavior. Provider credential recipe qualification remains adapter work. Do not
add LAN client discovery, dynamic negotiation, durable history or a native worker
without a demonstrated requirement. Hermetic work proceeds separately from live
qualification; no OAuth-feasibility milestone or transport bake-off is required.

## Key Risks / Unknowns

- Client-mode startup now bypasses local runtime and port preflight. Physical
  device behavior, readiness presentation and shutdown still need live qualification.
- Existing provider tests do not establish client admission, actual playback accounting or
  independent outcome retention; these need explicit new verification.
- A native WebRTC peer must expose external audio and complete tool events. Neither library
  availability nor the word WebRTC proves downstream echo handling or heard-audio accounting.
- Loopback evidence does not establish LAN/firewall, Windows or device behavior. A Mac-only
  worker does not establish Windows OpenAI support.
- Expanded tool coverage requires verified handlers and correlated results; full COMMS/Jester
  parity remains outside the initial native-client scope.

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
- Kiki desktop client mode works without local Core/runtime or competing Rio supervision
- the native-client spec's acceptance scenarios pass, including closure-before-dispatch,
  no replay, bounded loss detection and truthful retained outcomes
- credential lifecycle, device/echo behavior and recovery are qualified on declared targets
- existing Windows/local/Grok behavior is preserved; new OpenAI support is declared per platform
- owning docs are updated so this roadmap item no longer carries durable implementation detail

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

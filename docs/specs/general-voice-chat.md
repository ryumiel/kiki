# General Voice Chat

**Status:** Implemented and qualified for the scoped same-Mac General journey
with native OpenAI and the current English profile, without Core or DCS.

## Purpose and scope

A user can have a general voice conversation with Kiki on a Mac without starting
Core, simulated Core, or DCS. Rio and the existing native desktop client run on
the same Mac. The user starts a conversation, speaks using push-to-talk (PTT),
hears replies, interrupts, and ends the conversation.

This specification owns the General behavior and its DCS-free readiness rules.
[Native-client voice session](native-client-voice-session.md) continues to own
shared Start/End, PTT, media ownership, interruption, loss detection, finite
resources, and reconnect semantics. Its DCS action requirements apply to DCS
operation, not to General readiness. Its existing simulated-Core qualification
does not establish qualification of General.

## Requirements

### GV-01 — Explicit General configuration

Rio selects General or DCS from process startup configuration and holds that
selection until restart. The existing DCS selection remains the default;
General requires explicit selection. An in-session Activity selector is not
required. The existing DCS configuration remains available and retains its
behavior. General must not silently replace DCS behavior when Core is unavailable.

Rio reports its authoritative conversation mode through the native-client
contract. The client identifies General from that report, not from an independent
local label or an inference based on Core availability. Client and Rio use the same supported protocol version. A version mismatch
fails explicitly before operation admission; the user updates both peers.
Backward compatibility, version negotiation, fallback decoding, and old-peer
support are not required. Missing mode information cannot be inferred as General.

Operator-launched Rio and the existing desktop client mode are sufficient.
Automatic service installation, launch management, or a new client application
is not required.

### GV-02 — Independence from Core and DCS

Starting General allocates no Core control, state, or audio connection and
performs no Core authentication, synchronization, or reconnect attempts. General
does not require a DCS installation, simulator telemetry, or simulated Core.

Voice readiness depends on the client connection, provider readiness, and local
media readiness. An absent Core must not block Start, cause a degraded General
state, or produce recovery instructions asking the user to start Core. The
client either hides Core-action readiness in General or explicitly displays it
as not applicable; it must not present absent Core as a fault.

### GV-03 — General conversation without domain actions

General accepts ordinary conversation without requiring aviation phraseology,
cockpit context, or an F-14 role. The initial live qualification target is the
native OpenAI route and its current English profile. The deterministic adapter
supplies offline fixtures. Qualification of one route does not establish other
provider or multilingual support.

General advertises no tools for Core, DCS, or external actions. Unexpected
provider tool proposals are rejected before domain dispatch, including proposals
that resemble existing DCS commands. Merely connecting another service cannot
grant General execution authority. General must not claim access to live
cockpit state or claim that it performed an external action.

Conversation continuity within one active operation follows the existing native
session behavior. Persistent memory and restoration of a prior operation's
conversation are not required.

### GV-04 — Existing voice lifecycle

General follows NC-01 through NC-05 and NC-07 of the
[native-client specification](native-client-voice-session.md#requirements)
for explicit Start, PTT admission and commit, measured playback, interruption,
End, loss handling, and bounded resources. Core-specific clauses do not create
General dependencies.

Start or attachment alone does not activate microphone capture. End stops local
capture and playback and retires the voice operation without stopping Rio.
Fresh Start after End creates a new operation. Neither interruption nor a late
provider callback may restore retired speech or dispatch authority.

Standalone Go Rio on the OpenAI General route also accepts an explicit spoken
End during PTT. Its conversation-local tool can end only the operation that
owns the response. A valid call may accompany assistant audio. It uses the same
End behavior as the client, including retiring playback and keeping Rio
available for a new Start.

### GV-05 — Visible failure and explicit recovery

The client distinguishes unavailable Rio, provider/authentication failure, and
microphone/playback readiness problems, with recovery guidance for the affected
component. It never substitutes a local Core runtime or a competing provider
session when General cannot start.

Loss of operation authority stops media according to the existing bounded-loss
rules. After the underlying problem is corrected and readiness restored, the
user explicitly starts a new operation. Retired audio and uncommitted speech
are not replayed. Reconnection alone does not resume a conversation.

## Non-goals

- Radio Training, scenario evaluation, and training-progress storage.
- In-session Activity switching or cross-Activity conversation transfer.
- A capability registry, plugin framework, or external-action integrations.
- Remote clients, iOS, LAN exposure, and remote DCS execution.
- New audio transports, automatic voice activation, or provider failover.
- Packaging, distribution, and broader platform qualification.

## Acceptance criteria and verification

| Requirement | Required evidence |
|---|---|
| GV-01 | Configuration tests prove DCS remains the default, General requires explicit selection, and mode changes require restart; protocol/client tests prove authoritative mode display and explicit rejection of protocol-version mismatches. |
| GV-02 | A startup integration test with Core absent proves General can become voice-ready and makes no Core connection/authentication attempts; client tests prove absent Core is not presented as a General fault. |
| GV-03 | Tests verify General configuration on the native OpenAI route and offline deterministic fixtures. General advertises no domain action tools, and injected DCS and unknown tool proposals produce no domain dispatch. |
| GV-04 | Existing native lifecycle fixtures exercise General through the production session/gateway path, including PTT, interruption, End, and fresh Start. The [standalone provider fixture](../../kiki-rio/internal/voice/end_conversation_test.go) exercises the spoken End tool with synthetic PCM and confirms a fresh Start on the same service. |
| GV-05 | Failure tests cover Rio absence, provider failure, and media readiness loss; recovery requires fresh Start and does not replay retired input/output. |
| DCS regression | Existing DCS composition, tool dispatch, Core readiness, and unknown/no-replay regression tests pass. |
| Physical usability | A same-Mac client/Rio journey using the native OpenAI route and current English profile, with no Core process, demonstrates multiple conversational turns, audible replies, interruption, End, and a fresh conversation. |

Offline fixtures do not substitute for physical microphone/playback evidence.
The physical qualification records the tested configuration and observed limits
in the review/evidence system. It establishes no unmeasured latency guarantee.
The qualification boundary below separates reproducible software proof from the
required physical result.

## Qualification boundary

The [Go Rio qualification runner](../../scripts/qualify-rio-v3.cjs) exercises
the Rust Frontend with Go Rio using local and protected routes. It includes an
authenticated simulated Core journey. The Go [service tests](../../kiki-rio/internal/voice/server_test.go)
cover operation and provider behavior. The [Rust transport tests](../../crates/kiki-desktop/src/client_transport.rs)
and [desktop presentation tests](../../desktop/src/__tests__/deploymentComposition.test.tsx)
cover client behavior. Physical media qualification remains separate.

These software fixtures activate neither a real microphone nor audible speaker
playback. A separately observed same-Mac journey with native OpenAI and the current
English profile demonstrated multiple conversational turns, loud and clear
audible replies, PTT interruption, End, and a fresh conversation after Start.
Core was absent and reported not applicable. The tested revision, Mac/audio
configuration and operator observations belong in the issue/PR evidence system.

This result qualifies that scoped General journey. It establishes no acoustic
latency, echo/headset qualification, sustained-use reliability or physical
failure campaign. Earlier provider drops remain observations with unresolved
causes; a later successful interruption does not establish their cause or
guarantee their elimination. Neither this harness nor the earlier simulated-Core
[native-client qualification](native-client-voice-session.md#qualification-record-2026-10-05)
substitutes for the separate General operator observations.

## Contract authority and evidence

The [Activity/Capability decision](../adr/activity-capability-and-client-boundaries.md)
owns cross-module rationale; the
[Rio boundary](../arch/rio-boundary.md#intended-activity-and-capability-transition)
owns intended composition. The
[platform roadmap](../roadmap/pluggable-platform-architecture.md) owns delivery
sequencing. This specification owns General behavior only.

- [Contract registry](../../contracts/README.md),
  [native-client schema](../../contracts/native-client.schema.json), and
  [local client IPC](../ipc/native-client.md) own existing wire behavior and
  implement v2 authoritative mode reporting and applicable Core readiness.
  Their schema/profile and matching-peer/version-mismatch fixtures own those
  choices; this specification does not redefine wire fields or compatibility.
- [Rio boundary](../arch/rio-boundary.md) owns service composition.
  [Desktop documentation](../../desktop/README.md) owns client deployment and controls.

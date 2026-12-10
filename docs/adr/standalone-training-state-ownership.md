# Standalone Training State Ownership

## Context

[Radio Training](../specs/radio-training.md) defines the Training lifecycle and
playback prerequisites. The [shared conversation specification](../specs/shared-rio-conversation.md)
defines activity selection, restart and voice handoff. Before this decision, the Go Rio voice service serialized activity and
operation events. The Training provider held the scene, and the voice service
applied private results and committed progression through that scene. The standalone entry and the shared conversation entry must
reach the same application owner as the provider and media code are separated.

## Decision

The Go Rio process hosts the Kiki application. The Kiki Training domain owns
Training state in that application. Compose the owner once per live Rio service.
Keep one implementation selected for the life of each Training activity. Enable
selects the activity. An admitted Start creates a scene for that drill operation.
Retiring the operation discards its scene, and a later Start creates a fresh
scene even if the activity stayed selected.

Standalone Training enters through the same owner using its local operation
lifecycle. Desktop and headless deployments reach the owner through the Rio
instance they use. A supervisor can start and stop that process. The owner has
the lifetime of that process and requires neither Core nor a simulator.

The Kiki application composes the Training owner with the provider-neutral
Rio runtime. Kiki supplies domain behavior and consumes neutral task results
and output facts. The neutral runtime supplies task execution and output
primitives without depending on Training types, policy or state. Route
state transitions through the existing serialized Rio application dispatch.
The owner binds the scene, pending private result and output reservation to
the current activity and operation. It accepts an Assessor result only for the
current operation, peer, unrevoked epoch and exact attempt. It can hold an
early result for that same attempt until the attempt exists. Missing, timed-out
or rejected advisory evidence leaves the Director path independent. Provider
workers return correlated results and have no write access to the scene.

The current media attachment verifies the delivery terminal and exact played
sample count. The application owner advances progression once on a verified,
complete receipt that matches the current operation, peer, epoch and reserved
output. A provider completion, partial playback, duplicate receipt or late
receipt for retired output earns no progression. Eligible retired receipts can
still reconcile history under the existing rules.

An admitted voice handoff preserves the activity and scene in the same Rio
instance. It revokes the old delivery epoch and pending private results before
the new peer can act. A non-voice peer's disconnect leaves the active voice
operation in place. When the selected peer disconnects, Rio retires that peer's
delivery epoch and pauses the shared voice slot if the peer supported handoff.
It decides drill survival separately. Pending role setup for the departing peer
or an active hosted briefing retires the drill even when the shared voice slot
pauses. Loss of the active Training attachment without shared handoff also
retires the operation. An acknowledged operation eligible for recovery keeps its
scene through a recoverable shared voice pause and resumes on explicit voice
selection. When the loss retires the operation, discard the scene and require
a fresh Start. An explicit conversation restart retires the old activity and
opens fresh General state.
A Rio process restart also starts fresh. No client or replacement process
inherits a live scene.

Change ownership only before admitting a new Training activity. Switch at
process startup or after the previous activity has ended and its operation and
delivery authority are retired. Keep the selected implementation for the
entire activity, including handoff and disconnect recovery. Roll back by the
same boundary, starting a fresh activity on the previous implementation after
retirement. Never copy a live reservation or apply a worker result or receipt
from the other owner. Both implementations may exist during migration, with
one writer for each activity and operation.

## Client-owned migration path

The native [Training backend](../../crates/kiki-desktop/src/client_training.rs)
can own an explicitly selected radio drill through the
[activity owner extension](../ipc/rio-voice-v3.md#activity-owner-tasks-and-playback-facts).
Its scene lives with the authenticated native attachment. Window visibility and
media handoff leave that attachment and scene in place. Losing the authoring
attachment or its publication retires the drill even if another peer still
holds voice. A replacement must select and Start a fresh drill. No live
scene is copied between the client-owned and hosted implementations.

For the staged desktop path, start the client with `KIKI_CLIENT_TRAINING=1`,
connect Frontend to a compatible paired General Rio, and select Flight Training.
For Integration, enable the same option, launch with its existing `--protected-rio`
target, and select **Start Flight Training** or **End Flight Training** from its
native menu. Integration's additional protected client is an observer and never
claims media. Select voice through the existing voice controls and request the
briefing. A required Director or speech failure makes the owner unavailable and requires
a fresh Start. Integration shows a native notice for an interrupted drill. The staged
path is offered by OpenAI General Rio builds that include
the platform Training speech adapter.

The hosted path remains the default. The controlled
[timing comparison](../../kiki-rio/internal/voice/client_training_timing_test.go)
shows that the hosted path can send its first PCM before Director completion.
The staged path sends its first PCM after Director completion and synthesis. Both
admit the next capture while the Director terminal is held. Hosted interruption
retires the audible prefix without playback credit. Staged capture admission
cancels the old primary lease, and aborting the new capture still leaves the late
terminal and speech request stale. The wire comparison starts after a synthetic
briefing earns playback credit. Native scene progression is exercised independently
by the Rust backend tests. These fixtures measure event order using PCM at the
media peer. Incremental output,
cancellation parity, and combined qualification are required before default
cutover in [#1080](https://github.com/ryumiel/kiki/issues/1080).

## Rationale

| Host candidate | Startup and lifetime evidence | Consequence for Training |
| --- | --- | --- |
| Go Rio application | The [Go entrypoint](../../kiki-rio/cmd/kiki-rio/main.go) has a standalone Training route and serves the hosted voice paths. The [Rio topology](../arch/rio-boundary.md) documents local and supervised deployment. | The same application can accept lifecycle events and receipts whether a supervisor launched it or it runs independently. |
| Desktop or headless runtime | The [desktop supervisor](../../crates/kiki-desktop/src/supervisor.rs) and [headless entrypoint](../../crates/kiki-headless/src/main.rs) use the Rust runtime. Its [process supervisor](../../crates/kiki-runtime/src/supervisor/process.rs) manages Rio child lifetime. | Supervision can retire or replace a process. A Core-free standalone Rio does not pass through this runtime. |
| Client or media endpoint | The [shared conversation specification](../specs/shared-rio-conversation.md) allows paired clients to disconnect and transfers voice across devices. | Device state supplies delivery evidence. Its lifetime can end while the shared activity continues. |
| Provider worker or separate service | The [private Assessor extraction](https://github.com/ryumiel/kiki/pull/1061) separates optional task execution from where the result is applied. | A worker can finish after the operation is retired. Another process with its own state would need a new lease and protocol for serializing application events and retiring stale work. |

## Rejected alternatives

- Put the scene in the Rust runtime or Core. Standalone Go Rio would need
  another process or a second state implementation.
- Give the selected client the scene. Each device transfer would have to move
  pending application state while retiring the original device's authority.
- Keep mutation behind the Training provider or move it to a new service.
  Provider replacement and late worker results would still have to coordinate
  with the Rio operation and media lifecycle. In-process application ownership
  can use the same serialized dispatch that already observes both.

## Consequences

The Go Rio [application owner](../../kiki-rio/internal/voice/training_application.go)
controls writes to [the scene](../../kiki-rio/internal/voice/training_scene.go).
It receives events
from [voice dispatch](../../kiki-rio/internal/voice/server.go) and
[shared conversation](../../kiki-rio/internal/voice/shared_conversation.go)
through the application owner. Keep the standalone and hosted composition
paths, the [Assessor adapter](../../kiki-rio/internal/voice/training_assessment.go)
and the media adapters as consumers of that boundary. Follow the
[context and output split](https://github.com/ryumiel/kiki/pull/1063) for
context updates separate from speech and playback events. The
[Rio topology](../arch/rio-boundary.md) describes the resulting composition.

Keep the neutral runtime buildable and testable without the Kiki Training
package. Use the [behavioral baseline](https://github.com/ryumiel/kiki/issues/1057#issuecomment-7575506287)
to verify the successor with deterministic fixtures:

1. Start and finish standalone Training with Core and DCS absent. Exercise
   desktop and headless composition against Rio and confirm that each activity
   has one application writer, even with multiple paired endpoints. Observe
   committed transitions through the application owner and verify that the
   runtime and media adapters cannot write scene state.
2. Delay, fail and replay a private result across attempt, epoch and operation
   changes. Confirm that valid Director work proceeds and only a matching
   current result updates private advisory state.
3. Send a valid playback receipt, then exercise duplicate, partial, unverified,
   wrong-output, wrong-sample-count and retired-peer receipts. Verify exactly
   one progression commit and preserve the eligible late-history case.
4. Confirm Enable leaves the scene absent and Start creates it. Verify that a
   busy handoff rejection preserves the scene and current peer's authority,
   and that an admitted handoff keeps the same operation and scene while
   fencing old-epoch work. Confirm that a non-voice peer can leave without
   affecting the drill. Disconnect the selected handoff-capable peer after
   setup and briefing have finished. Verify a paused voice slot and the same
   operation and scene on explicit voice selection. Repeat the disconnect
   during pending role setup and during active hosted briefing. In each case,
   verify the voice slot still pauses, the operation and scene retire, late
   setup or output cannot restore them, and the next Start creates a fresh
   scene under the same activity selection. Verify that conversation restart
   clears Training while preserving selected voice and that process restart
   opens a fresh conversation.
5. For both cutover and rollback, hold a live activity across the switch
   request. Observe the original implementation commit before retirement and
   the intended implementation commit after a fresh activity starts. With
   the same media peer holding the new owner's reservation, deliver an
   otherwise-valid delayed receipt for the old reservation. Confirm that
   progression stays unchanged until the current receipt advances it once.
   Also deliver a delayed private result from the old operation and verify
   that it cannot update current advisory state. Verify one writer throughout.

The existing specifications continue to own lesson behavior and qualification.

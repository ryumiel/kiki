# Training State Ownership

## Context

[Radio Training](../specs/radio-training.md) defines the lesson and playback
prerequisites. A paired Rio can keep its conversation and voice device after
the client that selected Training disconnects. Training needs an explicit
owner lifetime so a replacement cannot advance or resume the previous scene.

## Decision

Frontend and Integration use one
[native Training module](../../crates/kiki-desktop/src/client_training.rs) for
the scene, attempts, role inputs and progression. It registers the activity on
a protected General connection. Explicit selection and Start admit a fresh
drill. Rio owns activity identity, task execution, output arbitration and
validated playback receipts through the
[activity owner protocol](../ipc/rio-voice-v3.md#activity-owner-tasks-and-playback-facts).

The authenticated authoring attachment owns the scene. Window visibility and
media handoff leave that attachment in place. Integration uses an observer
attachment for Training and assigns its voice device through the shared
media controls. Losing the owner or its publication retires the drill and
reports unavailability. A replacement must select and Start a fresh drill.
A current required model or speech failure also retires the drill.

## Rationale

The Training module can validate semantic decisions while Rio applies the same
operation, turn, cancellation and playback rules to any client activity.
The Director can release a provisional phrase as the model runs. The owner
confirms the complete result before the delivery can earn playback credit.
The Assessor runs in a separate private lane so a slow advisory leaves the
Director and playback available.

## Rejected alternatives

- Bind Training state to the selected voice device. Handoff would then need
  state transfer between clients with different permissions.
- Restore scenes when an authoring attachment reconnects. Restoring
  reservations would require a separate persistence and permission protocol.
- Use hosted Training as the ordinary paired composition. That makes the Rio
  service the owner of domain state and binds the lesson to its release cycle.

## Consequences

The native owner is the paired default when Rio advertises incremental
activity output. It requires a General provider with model-task support and a
platform role voice adapter. The protected authoring attachment is required
for paired and standalone Training. The standalone listener can become ready
before the owner connects. An unpaired client receives
`activity_owner_required` on voice Start. Connect a supported Frontend to a
protected profile, then select and Start a new drill. The local Integration
compatibility route retains its existing scoped Core authority.

The external Markdown memory authority continues to follow the
[external memory decision](external-markdown-memory-authority.md).

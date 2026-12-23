# Training State Ownership

## Context

[Radio Training](../specs/radio-training.md) defines the lesson and playback
prerequisites. A paired Rio can keep its conversation and voice device after
the client that selected Training disconnects. The
[shared conversation](../specs/shared-rio-conversation.md) separates voice
selection from the lifetime of an Activity.

## Decision

Rio owns one [lesson](../../kiki-rio/internal/training/lesson.go) in the
current job, conversation and Activity generation. Standalone and paired
clients select Flight Training with the same revision-checked request.
They capture speech, display results and report measured playback. Only Rio
can accept a final instruction and advance after its verified playback.
Clients never register a driven Training owner.

## Rationale

Keeping the scene, pinned materials, answers and assessment together allows
one device to start the drill and another to speak. Losing every device pauses
delivery. An authorized device can select voice and request a fresh delivery
without transferring progress or replaying a retired reservation.

## Rejected alternatives

- Binding progress to the authoring attachment would end another device's lesson on disconnect.
- Restoring progress after a job ends could associate late effects with a new drill.

## Consequences

Explicit Activity End, conversation restart, loss of required instructions,
job termination and Rio restart discard the lesson. Temporary model, voice
or playback failures leave the stage available for retry. Completion retains
review until End. General and DCS permissions and the generic
[owner protocol](../ipc/rio-voice-v4.md#activity-owner-tasks-and-playback-facts)
remain independent. The operator controls lesson access through the
[external memory decision](external-markdown-memory-authority.md).

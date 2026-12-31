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
They capture speech, display results and report measured playback. Kiki
authors the lesson. One Primary Agent chooses the role and words from
the pinned lesson and exercise conversation. Rio owns that conversation,
validates responses and controls audio. Playback establishes delivery only.
Clients never register a driven Training owner.

## Rationale

Keeping the exercise connection and pinned materials in Rio allows
one device to start the drill and another to speak. Losing every device pauses
delivery. An authorized device can select voice and request a fresh delivery
without transferring state or replaying a retired reservation. One Agent
can explain an earlier instruction and resume radio practice without a
separate grading service or a second copy of dialogue history.

## Rejected alternatives

- Binding practice to the selecting attachment would end another device's lesson on disconnect.
- Restoring lesson state after a job ends could associate late effects with a new drill.
- Encoding stages in Rio would require code changes for another lesson and force a repeat after interruption.

## Consequences

Explicit Activity End, conversation restart, loss of required instructions,
job termination and Rio restart discard the lesson. Temporary model, voice
or playback failures allow fresh requests. A new provider connection may
lose earlier turns. Questions, retries and repeats use the same conversation
while available. No completion gate ends practice. General and DCS permissions and the generic
[owner protocol](../ipc/rio-voice-v4.md#activity-owner-tasks-and-playback-facts)
remain independent. The operator controls lesson access through the
[external memory decision](external-markdown-memory-authority.md).

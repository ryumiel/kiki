# Condition alert ownership

## Context

A pilot can ask for an alert, change it during a later turn and cancel it
while observations are unavailable. The [condition alert rules](../specs/interaction-model.md#condition-alerts)
tie that request to a voice operation. Simulator observations and speech
can become available at different times.

## Decision

Rio owns the condition tools and the lifetime of each requested watch.
It evaluates the observations it applies, retains matches and decides
what to say and when to speak. Core supplies qualified observations and
computes simulator-specific values such as destination ETA. Integration
checks the source and coverage and forwards observations over the
[authorized Core connection](activity-capability-and-client-boundaries.md#provider-authority).

Transfer the condition tools, evaluation and notification policy together.
When observation continuity breaks, Rio suspends affected evaluations
and applies the recovery rules when valid observations return.

## Rationale

Rio knows which voice operation owns a request and whether speech is
still pending. Keeping those facts with the watch lets one owner retire
both the request and its queued output on cancellation or replacement.
Activities can supply different observations without each implementing
the same request lifecycle and wording policy.

## Rejected alternatives

- Keep evaluation and wording in Integration. Every participating Activity
  would have to coordinate its watch state with Rio’s speech queue.
- Fall back to Integration during gaps. Two evaluators could retain
  different first matches or deliver an alert after its cancellation.

## Consequences

Rio must retain enough state to distinguish an interrupted observation
stream from the end of a voice operation. The
[shared replay cases](../specs/interaction-model.md#shared-observation-cases)
exercise that distinction.

Until [the condition migration](https://github.com/ryumiel/kiki/issues/1273),
Integration still registers and evaluates DCS conditions and sends
[scoped notices](../ipc/rio-voice-v3.md#dcs-core-relay) to Rio for speech.
Remove this paragraph in the PR that switches ownership to Rio.

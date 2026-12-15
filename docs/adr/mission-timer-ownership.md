# Mission timer ownership

## Context

A mission timer can fall due while DCS is disconnected. A pilot can also
cancel a reminder while speech is waiting. The mission clock and the
voice operation have different lifetimes.

## Decision

Rio owns registration, cancellation, expiry, reminder wording and pending
speech for mission timers requested through Rio. Core supplies mission
identity and qualified clock observations, including rate and corrections.
Integration relays those observations over the verified connection.
Only one owner evaluates each timer for expiry.

## Rationale

Rio can compare a retained deadline with the first valid elapsed time
after recovery. Keeping the request and its speech together lets Rio
honor cancellation even after expiry. Recovery then needs no replay of
Core’s finite completion history.

## Rejected alternatives

- Keep expiry in Core and reminders in Integration. Recovery would depend
  on retaining both a completion record and its operation binding.
- Run both evaluators during migration. Either could enqueue a second
  reminder or act on a cancellation the other has already accepted.

## Consequences

Rio must verify mission continuity before resuming a suspended timer and
retire pending speech with its operation. The [timer cases](../specs/interaction-model.md#mission-timers)
cover both boundaries.

Today [Core starts and expires mission timers](../ipc/rio-voice-v3.md#timer-requests)
and Integration queues notices. Remove this paragraph when the
[implementation change](https://github.com/ryumiel/kiki/issues/1275)
switches the Rio tools and delivery path together.

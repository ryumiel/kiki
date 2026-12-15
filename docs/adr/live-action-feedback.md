# Live action feedback

## Context

A DCS action can reach both card and PTT subscribers while leaving no
session history. An observing Frontend can also reconnect after the action.
The [feedback paths](../arch/ui-observability.md#live-input-and-action-feedback)
describe how those conditions affect presentation.

## Decision

Use the actual response to each fresh invocation as the single source of
its live action result. Integration owns feedback for DCS, including on
Windows headless. Frontend owns feedback for its own input and observes
DCS results silently. Keep independent events such as automatic checklist
progress tied to the change that produced them.

## Rationale

The response distinguishes admission, execution and rejection even when
no trace or collector exists. The client knows which input and output
environment it serves. It can apply display and sound preferences separately
without waiting for another client or reconstructing request identity.

## Rejected alternatives

- Driving sound from session history would miss untraced actions and risk
  replaying old results during recovery.
- Letting cards and PTT each signal completion can double playback. Matching
  by time or intent can suppress a second legitimate request.
- Treating Rio approval as completion would announce success before Core
  determines the outcome.

## Consequences

The transition is incomplete. [#1266](https://github.com/ryumiel/kiki/issues/1266)
must move sound selection to the owning client and retire duplicate triggers.
[#1268](https://github.com/ryumiel/kiki/issues/1268) must then move visual
publication while preserving [VR output and lifecycle](../arch/vr-system.md#feedback-transition-checks).
Neither step requires a new history field or a second VR producer.

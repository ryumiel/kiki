# Ownership of problem reports

## Context

A user can ask Rio to record a problem on one device and switch playback
to another before the reply arrives. The user needs one place to find,
correct and synchronize that observation.

## Decision

[Primary Memory](external-markdown-memory-authority.md) owns the record
across devices and Activities. The [recording rules](../specs/feedback.md)
govern consent. Only the Memory publisher confirms the local write.
Pairing grants no separate report access or publication authority.

## Rationale

One repository gives recall, correction and recovery the same history.
A device change cannot transfer ownership of an in-flight save. Developers
can inspect an authorized clone without a second reporting service.

## Rejected alternatives

- **Keep a separate Outbox.** A second original can diverge from the
  corrected observation and needs independent permissions and recovery.
- **Provide a model-free form.** A second admission path would need its
  own consent, storage and failure rules.
- **Write on the playback device.** Switching devices would split the
  history and leave recovery dependent on the original client.

## Consequences

Recording requires a model and a writable Primary. A failed save has no
fallback destination. Existing private archives stay outside Memory lookup
and maintenance. External sharing requires a separate user decision.

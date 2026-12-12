# Feedback Outbox ownership

## Context

A user can start a conversation in Frontend, switch playback to Integration
and look for a report on another device. If the save reply is lost during
that handoff, the user needs to know where to check before asking again.
A conversation or a playback device can disappear while the report is
still useful.

## Decision

Each Rio owns one persistent Outbox of Markdown originals and their save
receipts. Explicit pairing with that Rio is the trust decision for shared
access. It includes directly paired modules. The user decides when to file
a report and what to share outside the Outbox.

## Rationale

Keeping each original with its receipt gives every connected client the
same answer about a save, even after the submitting app exits. Rio can
resolve a retry without asking a model to reconstruct the report. Binding
access to the paired installation keeps that answer available across media
handoffs and gives the host one place to revoke access.

A report describes what the user observed. It may be incomplete or wrong.
Keeping it separate from [external Markdown Memory](external-markdown-memory-authority.md)
lets the user preserve the original without making it a source for future
answers or authorizing publication.

## Rejected alternatives

- **Write back to the originating app.** Saving near the input works for
  one device but leaves other clients dependent on that app for recovery.
- **Keep offline capture and synchronize later.** A disconnected client
  could record a report immediately, but a pending copy and an uncertain
  Rio save would leave two places to check. Switching hosts would also
  require a new decision about where that private copy may go.
- **Forward reports automatically.** Routing directly to an agent or issue
  tracker would disclose the observation before the user could inspect
  the original and choose a recipient.

## Consequences

The shared Outbox requires a connection to the selected Rio. A paired
module can see earlier reports, so users must understand that access when
they pair it. Pairing does not grant general file access.

The desktop apps still save separate offline originals. The
[connected Feedback workflow](../specs/feedback.md#shared-outbox-proposed)
and [negotiated exchange](../ipc/rio-voice-v3.md#feedback-outbox-proposed)
remain unimplemented. At cutover, leave [existing files](../getting-started.md#locate-offline-feedback)
in place without importing or deleting them.

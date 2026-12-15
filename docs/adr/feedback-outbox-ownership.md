# Feedback Outbox ownership

## Context

A user can start a conversation in Frontend, switch playback to Integration
and look for a report on another device. If the save reply is lost during
that handoff, the user needs to know where to check before asking again.
A conversation or a playback device can disappear while the report is
still useful.

## Decision

Each request has one owner, selected by its input route at admission.
Until the [conversation switch](../specs/feedback.md#recording-transition),
the paired Rio owns all reports in its Outbox. At the switch, explicit
conversational reports become ordinary Primary memories. Rio's Memory
publisher handles retries, and Primary governs recall, edits and automatic
maintenance. A complaint alone grants no permission to record it.

After the switch, the Outbox accepts new reports only through the
dedicated form. Removing the dedicated feature ends that route.
Explicit pairing grants shared Outbox access, including to directly
paired modules. Users decide what to share externally. Neither a handoff
nor a failed save changes the owner.

## Rationale

Keeping each original with its receipt gives every connected client the
same answer about a save, even after the submitting app exits. Rio can
resolve a retry without asking a model to reconstruct the report. Binding
access to the paired installation keeps that answer available across media
handoffs and gives the host one place to revoke access.

Users who ask Rio to remember a problem need to find and correct it later.
[Primary](external-markdown-memory-authority.md) supports that work and
keeps the original observation in Git history. A separate form still
needs a receipt that a paired client can check without a model.

## Rejected alternatives

- **Keep an Outbox copy for recovery.** Two originals would leave a
  correction in Primary invisible to a client reading the other copy.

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

The conversation switch and form removal are both pending. Today the
Outbox also handles conversational reports. The following access rules
apply only to routes still using the Outbox.

The shared Outbox requires a connection to the selected Rio. A paired
module can see earlier reports, so users must understand that access when
they pair it. Pairing does not grant general file access.

Rio serves the [negotiated exchange](../ipc/rio-voice-v3.md#feedback-outbox).
Both desktop apps use the [connected Feedback workflow](../specs/feedback.md#shared-outbox).
They leave [existing files](../getting-started.md#locate-offline-feedback)
in place without importing or deleting them.

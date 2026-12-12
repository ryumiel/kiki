# General Configuration Ownership

## Context

The person editing General settings can use Frontend while Integration
carries voice and another connection holds the conversation definition.
In a [shared conversation](../specs/shared-rio-conversation.md#general-response-detail),
which device happens to speak next should have no bearing on whether a
saved preference takes effect.

## Decision

Each Rio owns one durable General configuration containing User Profile,
AI Persona and Response Detail. Only explicit edits change it. Rio binds
one revision to each admitted input through its final response. Handoff,
Restore and conversation restart leave the record intact.

Explicit pairing is the trust decision. Every currently enrolled peer
that negotiates support, including a directly paired third-party module,
can read the full record and submit version-checked edits. An app name
confers no rights. Revocation ends access.

Editing grants no access to other devices' local settings or provider
credentials. It confers no voice, definition, Activity or execution grant.
Saved text can guide personalization but cannot authorize an action.
The [Activity and Capability decision](activity-capability-and-client-boundaries.md)
governs those separate grants. Activity providers retain their own prompts.
Learned Memory and explicit configuration remain independent.

## Rationale

Rio sees both the completed save and the next input grant. It can order
them even when they arrive from different devices. A single revision
keeps the three fields together across a tool continuation and lets two
editors detect conflicting saves. Using the existing enrollment boundary
also lets an explicitly trusted module participate without relying on a
self-reported application identity.

## Rejected alternatives

- **Store settings per installation.** A successful edit on one device
  leaves another speaker using a different default. Restore can bring
  back that device's stale prompts.
- **Replace the conversation definition on every save.** Only the author
  can replace it. Giving editors that power couples personalization to
  tool registration, and the definition disappears when its author leaves.
- **Derive settings from Memory.** Learning, correction or forgetting
  could silently change an explicit choice. General settings must work
  without the [external Git source](external-markdown-memory-authority.md).

## Consequences

Pairing a module exposes the full profile to it and allows it to change
future replies for everyone using that Rio. A separate Rio has its own
record. Revoking a peer cannot retract information it has already read.

The [shipped native path](../arch/rio-boundary.md#proposed-general-configuration)
still uses client-authored prompts and can include a Git preference.
Implementing this decision requires Rio persistence, admission and
composition changes and compatible clients. The [proposed exchange and
cutover](../ipc/rio-voice-v3.md#proposed-shared-general-settings) require
separate interface approval. Keep the [preference retirement gate](../tools/kiki-cli-memory.md#proposed-removal-after-settings-cutover)
until the shared path has been verified.

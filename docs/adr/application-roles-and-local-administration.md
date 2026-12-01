# Application roles and local administration

## Context

The existing desktop application selects a runtime or Rio-client deployment mode.
Its settings commands and window lifetime assume their current process host.
Separating the common Frontend from DCS Integration needs an explicit authority
boundary without relocating Core domain rules or Rio conversations.

## Decision

Frontend owns presentation and explicit native client sessions. It never starts
the DCS runtime. Integration embeds that runtime, owns runtime configuration and
its independent settings window, and exposes a bounded local administration
adapter. Integration edits its settings through the direct owner adapter.
Frontend edits its own preferences and uses the local administration adapter
for passive observation. The product endpoint rejects legacy Frontend settings
and temporary-action mutations. Both paired apps may edit
the settings Rio owns. Only Integration edits cockpit device, binding and VR
settings. The pilot can open Integration settings on the DCS PC with Frontend
closed. The cockpit UI also provides conversation Start and End during migration.

Rio remains a separate service and retains native provider credentials and
conversation policy. Standalone Rio owns its process lifecycle through a
same-user [local management endpoint](../ipc/rio-local-lifecycle.md).
On Windows and macOS, Frontend supervises the General Rio child it launches
using [supervised Frontend admission](../ipc/rio-voice-v3.md#supervised-frontend-admission).

The [application behavior](../specs/application-roles-and-lifecycle.md) owns roles,
settings, lifecycle and support requirements. The
[administration boundary](../ipc/integration-admin.md) owns attachment, trust,
state handoff and recovery semantics. Each configuration resource has one writer
authority; connecting another presentation does not create another writer.
Shared Zustand stores are UI projections, never replacement Core/Rio state
machines. Native and Integration connections retain independent identities.

Keep protected settings separate for Frontend and Integration in each selected
installation context. Same-user development and installed Integration have
independent settings custody and administration identities. Diagnostic and
session output locations are independent of this custody and addressing. The
[app data guide](../getting-started.md#app-data-directories) describes path
selection and overrides.

Use private same-user local administration, separately authorized from Core and
Rio voice. The selected macOS Unix stream and Windows local named-pipe mechanisms
require platform security proof before implementation claims. There is no
automatic network fallback or remote administration. This isolates other users
and unintended browser clients; it does not attest an executable or defend a
compromised account against another process running as that account.

## Rationale

Explicit entrypoints prevent missing or migrated preferences from starting flight
resources in Frontend. One runtime/configuration owner preserves flight lifetime
when a settings window closes and gives Integration and CLI writers the same
validation and conflict behavior. Separating credential purposes prevents a Core
token or voice attachment from becoming administrative authority. Standalone
Rio can confirm and retire the currently observed instance independently of
Integration and its runtime. Supervising General Rio gives Frontend custody of
that specific child, including recovery and retirement.

Separate development custody lets developers work under the same OS account
without changing installed settings or targeting its administration endpoint.
Independent output locations let operators redirect diagnostic and session files
without changing which Integration installation holds the writer lock.

Owner revisions and subscription-before-snapshot handoff prevent delayed queries,
events and command returns from rolling projections back. Bounded resynchronizing
current state avoids introducing an event-sourcing system; visible history gaps
preserve honest recovery claims.

## Rejected alternatives

- Shared writable files: concurrent UI, CLI and automatic saves can overwrite
  each other and disagree about application versus persistence success.
- Shared development and installed custody: a checkout could write installed
  settings or connect to the installed administration target by default.
- Administration over Rio voice: couples runtime management to conversation
  admission and media lifetime, including General/Training that need no Core.
- Loopback HTTP/WebSocket administration: familiar but adds listener, browser
  origin and request-protection obligations unnecessary for local-only management.
- Infer runtime role from absent settings: turns a configuration recovery path
  into implicit flight-resource acquisition.
- Durable event replay before the split: unnecessary infrastructure for bounded
  state recovery and does not make existing history complete.

## Consequences

The Windows and macOS applications already have separate roles and a local
administration path. Removing the Frontend write path preserves Integration's
configuration and runtime ownership and can ship with the existing service. Existing
native-client and Core–Rio contracts continue to govern the shipped routes.

Implementers must verify platform endpoint protection, all writers and native
mutation sites, operational bounds and resource cleanup. Failed feasibility or
materially different semantics return to the repository's interface decision
gate. Existing headless uses and native combinations remain supported within
their qualification limits. The broader desktop navigation redesign remains
separate under the [desktop roadmap](../roadmap/desktop-ui-and-api-surface-reorganization.md).

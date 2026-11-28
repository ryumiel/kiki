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
adapter. The shipped transition UI renders Integration settings through either the
direct owner adapter or the Frontend local adapter. As the clients migrate,
retire the embedded editor. Each app edits its own settings. Both paired apps
may edit Rio-owned settings through Rio, while Integration remains the sole
editor of cockpit devices, bindings and VR settings. This boundary lets a VR
pilot configure the DCS PC with Frontend closed. Rio remains a separate service and retains native
provider credentials and conversation policy.

The [application behavior](../specs/application-roles-and-lifecycle.md) owns roles,
settings, lifecycle and support requirements. The
[administration boundary](../ipc/integration-admin.md) owns attachment, trust,
state handoff and recovery semantics. Each configuration resource has one writer
authority; connecting another presentation does not create another writer.
Shared Zustand stores are UI projections, never replacement Core/Rio state
machines. Native and Integration connections retain independent identities.

Use private same-user local administration, separately authorized from Core and
Rio voice. The selected macOS Unix stream and Windows local named-pipe mechanisms
require platform security proof before implementation claims. There is no
automatic network fallback or remote administration. This isolates other users
and unintended browser clients; it does not attest an executable or defend a
compromised account against another process running as that account.

## Rationale

Explicit entrypoints prevent missing or migrated preferences from starting flight
resources in Frontend. One runtime/configuration owner preserves flight lifetime
when a settings window closes and gives both settings presentations the same
validation and conflict behavior. Separating credential purposes prevents a Core
token or voice attachment from becoming administrative authority.

Owner revisions and subscription-before-snapshot handoff prevent delayed queries,
events and command returns from rolling projections back. Bounded resynchronizing
current state avoids introducing an event-sourcing system; visible history gaps
preserve honest recovery claims.

## Rejected alternatives

- Shared writable files: concurrent UI, CLI and automatic saves can overwrite
  each other and disagree about application versus persistence success.
- Administration over Rio voice: couples runtime management to conversation
  admission and media lifetime, including General/Training that need no Core.
- Loopback HTTP/WebSocket administration: familiar but adds listener, browser
  origin and request-protection obligations unnecessary for local-only management.
- Infer runtime role from absent settings: turns a configuration recovery path
  into implicit flight-resource acquisition.
- Durable event replay before the split: unnecessary infrastructure for bounded
  state recovery and does not make existing history complete.

## Consequences

This is an approved target baseline. The application split, administration server,
exclusive writer admission and lease cleanup are not yet implemented by these
definitions. The current desktop bootstrap remains in place
until its implementation changes. New definitions do not change the existing
native-client or Core–Rio wire protocol.

Implementers must verify platform endpoint protection, all writers and native
mutation sites, operational bounds and resource cleanup. Failed feasibility or
materially different semantics return to the repository's interface decision
gate. Existing headless uses and native combinations remain supported within
their qualification limits. The broader desktop navigation redesign remains
separate under the [desktop roadmap](../roadmap/desktop-ui-and-api-surface-reorganization.md).

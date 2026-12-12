# Shared Kiki Rio conversation

## Delivery boundary

The standalone General service defaults to loopback. A protected deterministic,
OpenAI, or Grok profile can also accept
[explicitly enabled LAN connections](../ipc/rio-local-lifecycle.md#manage-protected-lan-access).
The [protected conversation transport](../ipc/rio-voice-v3.md#protected-shared-conversation)
covers server attachment, recovery, and restart. See the delivery sequence for
the remaining client and activity work.
See [User-editable prompts](#user-editable-prompts) for how the selected voice
client supplies prompts during migration.

The [verified Integration relay](../ipc/rio-voice-v3.md#dcs-core-relay)
publishes the Core activity definition and tool catalog to protected Rio.
Core owns simulator state, validation, and execution. OpenAI and Grok use the
same admitted definition and scoped routing rules.

## Service lifecycle and pairing

Users can start Rio independently on its host or select **Start local Rio** in a client
on the same computer. If Rio is already running, the client connects to it. Rio keeps
running after the last client closes. The host and local clients offer **Stop Rio**.
Before stopping, they show which clients are connected and explain that stopping Rio
ends the shared conversation for everyone. Remote clients can connect and disconnect.

Before upgrading or pairing, review [whole-Outbox access](../getting-started.md#shared-rio-feedback).
Every paired installation can read all past and future feedback.

Rio supports same-machine and same-LAN connections. On the Rio host, select
**Add client** to display the numeric address with its port and an eight-character
code in `XXXX-XXXX` form. Use the host's enabled LAN address when pairing from
another device. Enter the address and code in the new app. The code accepts
either letter case and the hyphen is optional. The host operator can also issue
a code through the same-user [Rio CLI](../ipc/rio-local-lifecycle.md#issue-a-pairing-code).

The host also shows the same invitation as a QR code. On iPhone, enter or
select the Rio address, open **Pair with Rio**, then select **Scan QR code**.
The QR contains only the displayed code. It goes through the same pairing
exchange as a typed code. An unrelated QR stays in the scanner and triggers
no connection. The app requests camera access when the user selects Scan,
releases the camera when scanning ends or the app leaves the foreground, and
offers typed entry after refusal or cancellation.

Rio holds one open invitation for five minutes. A new code replaces it and a
Rio restart clears it. The host allows five proof attempts in total across
clients and its local and LAN listeners. An attempt counts once Rio starts
checking a well-formed client share, even if the client disconnects. The fifth
attempt can complete. The first successful registration consumes the
invitation. Reconnect with a saved pairing continues while an invitation is
open. New enrollment requires current Rio and client versions supporting
the short code. Existing installations retain their saved pairing across the
upgrade.

Each installation remembers the address after a successful authenticated
connection. If the address changes, enter the new address and reconnect with
the saved pairing. Rio's identity must match the pinned identity. If a
different Rio answers, the app reports the identity change and requires a
fresh pairing before sending any credentials, settings or voice. During new
enrollment, **Find Rio Hosts** lists available hosts on the local network.
Choosing a host fills its address. The user can also enter the address
manually, then complete pairing with the invitation code.

Pairing grants access to the conversation, available commands, and remote
viewing and editing of shareable Rio settings. No separate management
permission is required.
Rio validates and applies requested changes and reports the effective settings.
Provider credential values stay on the host. Revoking an installation on the
host ends that installation's access. Frontend and Integration each edit
their own device settings.

Users can upgrade Rio and their clients one device at a time. Each connection
exposes the capabilities both peers support. Voice handoff requires support
from all participating clients. When the base protocols are incompatible,
the client identifies which component needs an update.

To restart macOS Flight Training while Rio is still finishing speech from
the previous session, update both Desktop and Rio. An older Desktop can
disconnect after 12 seconds while the new Rio is waiting to start the next
session. An older Rio counts that wait against its nine-second setup budget.

Frontend and Integration pair separately, including on the same computer. Each
installation has its own identity and credential. On Windows and macOS, desktop
Kiki apps under the same OS account share a stable device identity for routing.
Different accounts have distinct device identities. Settings and credentials are
stored per app. Revoking one installation leaves the others paired.

When Rio starts requiring a registered device identity, each installation enrolled
without one needs a fresh one-time code. A client that cannot supply the identity
needs an update first. An updated client with an older pairing asks for a new code.
Rio requires explicit re-enrollment before admitting that installation again.
Re-enrollment preserves local settings and prompts. Ordinary restarts and compatible
updates preserve the new pairing. An independent module connecting directly pairs
once per installation with that Rio host and reconnects with its own credential.
The Core that Integration runs uses Integration's existing pairing.

### User-editable prompts

**Today**, each Frontend and Integration installation stores separate
General and DCS prompts locally. Each pair consists of a free-text
**User Profile** and **AI Persona**.

| Prompt | General Conversation example | DCS example |
|---|---|---|
| User Profile | “Call me Min. I prefer explanations in Korean.” | “My callsign is Raven. I’m learning F-14 terminology in English.” |
| AI Persona | “Use a relaxed tone and lead with the main point.” | “Speak like a calm RIO and keep flight status reports short.” |

With [native General authoring](../ipc/rio-voice-v3.md#base-definition-authoring),
the selected voice client offers its General prompts as part of the conversation
definition before starting voice. Voice handoff preserves an active definition.
If the author disconnects, the selected voice client reports that General needs
a definition. Select **Restore General** to publish the selected client's saved
prompts and continue in the current voice operation. Restarting the conversation retires the definition and lets
the selected voice client supply its latest saved General prompts.

During migration, Rio retains the selected voice client's DCS prompt copy for the
conversation. Older clients also send their General prompts with their first Start
request. Prompt text guides forms of address, tone, and explanations. The service
contract governs tool availability and execution authority. Core supplies the
readings for flight reports.

### General response detail

**Current behavior.** The [native General definition](../../crates/kiki-desktop/src/client_base_definition.rs)
asks for brief replies in English. A configured [Git preference](../tools/kiki-cli-memory.md)
can select brief or detailed replies when the request permits. The app has
no separate saved detail control.

**[Accepted direction](../adr/general-configuration-ownership.md), pending implementation.**
One Rio keeps one durable
General User Profile, AI Persona and **Response Detail** for everyone paired
with it. Pairing a third-party module directly gives it the same access
to the full profile, persona and detail as Frontend and Integration once
both peers negotiate support. Any of them can edit all three together, even
while another device speaks. Show the connected Rio and its last confirmed
values. A fresh Rio starts with empty prompts and **Brief**. The other choice
is **Detailed**. This supersedes the installation-local design in
[#1169](https://github.com/ryumiel/kiki/issues/1169).

Only an explicit save changes the record. Microphone, output, PTT and
connection settings stay local. Activity providers retain their own prompts.
Learning, correcting or forgetting Memory never updates these fields. Leave
existing client files and Git data untouched. Never use either to seed Rio.

An Activity's required format takes priority. Within that format, honor an
explicit request for this turn, then the saved detail, then Brief if unset.
Profile and persona guide address and tone. Ending an Activity removes its
instructions. A spoken request changes no subsequent default.

Rio [captures the settings](../arch/rio-boundary.md#proposed-general-configuration)
when it grants input. A save confirmed before the next grant applies even
if voice has changed hands. See the [proposed exchange](../ipc/rio-voice-v3.md#proposed-shared-general-settings)
for drafts, conflicts, reconnect and older peers.

#### Verify a change during speech

For cutover, pair real Frontend and Integration installations with one Rio
process over protected native connections. Use different legacy prompts,
no Git source and a persistent temporary Rio data directory. Run the
scenario through both [realtime adapters](../../kiki-rio/internal/voice/realtime.go)
with recording provider peers that can pause a turn and request a read-only
General tool. Ask for conversation status to authorize the matching read
on each turn that exercises a tool continuation. Correlate grants and
revisions with actual model inputs.

- For OpenAI, inspect session instructions together with each
  `response.create`, including the tool continuation.
- For Grok, inspect the turn-specific `session.update` at audio commit and
  again before the General tool-result continuation. Verify that the next
  turn replaces the prior instructions before model execution.

Require one copy of each applicable marker and detail rule in the effective
input on both paths. Reply length
and the [mock editor test](../../desktop/src/__tests__/ConversationPromptSettings.test.tsx)
alone cannot prove admission or persistence.

| Action | Required observation |
| --- | --- |
| Have Frontend register General and save distinct profile and persona markers with Brief (A). Start speaking there and pause after the grant. | Both editors read A. Record the author, aliases and voice owner. |
| Save both new markers and Detailed (B) from Integration before speech ends. Finish the turn and its tool follow-up. | Both model calls use A throughout. The save changes neither the definition nor voice or tool rights. |
| Speak next on Frontend, then Integration, then Frontend, transferring voice explicitly. | All three grants use B without Restore. Repeat with editor and speaker reversed. |
| Disconnect the author. Restore General from the other device. Restart the conversation and register again. | Observe the required registration each time. Every new turn retains B despite different local prompts. |
| Stop Rio, start a fresh process on the same directory and reconnect both clients. Then switch one to a fresh second Rio. | Both read the same B revision and use B on the first Rio. The second starts empty and Brief. Its saves and drafts stay separate. |
| Race two edits based on B. Inject a failed store commit, then drop a successful reply and reconnect. | One writer wins the race. Keep the losing draft. Failure preserves the prior revision across restart. Re-read after reply loss without replaying the write. |

Run these cases independently from saved Detailed (B). Inspect the effective
model input at each grant and follow-up. After each step, read back all
three fields and the revision and require an exact match with B.

- Start an Activity requiring a single fixed line. Ask for a detailed
  explanation. Verify that the required line format governs the response
  with no instruction to expand it. End the Activity and verify the next
  unrestricted turn uses Detailed without the Activity instructions.
- Ask for a brief answer in General. Verify Brief governs only this turn,
  then verify Detailed governs the next unrestricted turn. Check that
  each General marker appears once in each effective input.
- Correct a learned Memory, then forget it. After each operation verify
  the next unrestricted turn still uses B's profile, persona and Detailed.

On both realtime adapters, withhold registration and verify that General
input is denied and no model call occurs. Exercise fallback composition
separately in a [composer fixture](../../kiki-rio/internal/kikiapp/interaction.go).
Supply a synthetic turn with no registered context, General instructions
enabled and an immutable copy of B. Inspect the resulting instructions for
one copy of each marker, the Detailed default and the one-turn override
rule. Repeat through a continuation with a newer live revision and require
B throughout. This checks composition only. The deterministic audio
responder cannot provide model-input evidence.

Exercise the [mixed-peer rules](../ipc/rio-voice-v3.md#proposed-shared-general-settings)
with distinct activation and definition actors. Once an activation entry
point is approved, try it as a paired peer without activation authority
with a vacant slot and a compatible client ready. Require denial. Verify
the mode remains disabled after restart and legacy registration and voice
still work. A settings request must never enable the feature.

With a legacy definition live, have the authorized operator attempt
activation. Verify deferral without displacing the author. Use a protected
author fixture to retire its own definition, then have the operator retry
with the slot vacant. Reconnect, negotiate, register from the compatible
client and verify the first input succeeds with Rio's settings and no
legacy prompt. Repeat using the shipped native client's conversation
restart to free the slot. Check that a racing legacy registration either
delays activation or fails to acquire the slot after activation.

With shared settings enabled and B saved, test Start and Restore separately.

1. Start as a non-author with another attachment holding a compatible
   definition. Expect registration to return `conflict` and voice to proceed
   using B. In a separate run start with a vacant slot. Require
   `definition_required` and no General model call.
2. With legacy voice running, disconnect the author. Press PTT and observe
   the input denial with `definition_required` that enables Restore. Have
   another compatible attachment register before pressing Restore. Expect
   `conflict` and a successful next PTT using B and the new author's bindings.
3. Repeat the denial but leave the slot vacant through Restore. Require
   `definition_required` and no General model call until a compatible author
   registers. Check that an incompatible definition also blocks access.

In every case reject legacy replacement, check the legacy client never
gains author rights and verify no legacy prompt enters the model input or
changes B or its revision. Keep the
[current baseline](../tools/kiki-cli-memory.md#preference-retirement)
until these checks pass.

#### Verify paired access

Pair a third-party module directly under its own label. Negotiate the
feature and read all three fields. Save new values with the read revision
and confirm both native editors see the new record. Repeat with a different
app label. Neither label changes access. Verify the module receives no
provider credential values and cannot change another device's settings,
take voice, replace the author's definition or execute a tool through a
settings request. Confirm the existing owners and bindings remain intact.

Test timer start and Activity selection separately. Begin each trial in
General with no timer or Activity selected. Use an enrolled speaker with
the required permissions, a definition offering both aliases and a
published, selectable Activity with all required providers available.

Have the paired module save a persona requesting the action. Have the
speaker ask an unrelated question. Make the recording peer propose the
action with valid arguments. Require rejection for lack of speaker intent
before execution and unchanged timer and Activity state. From equivalent
initial state, have the speaker explicitly request that same action. Use
the same alias and arguments, satisfy any required confirmation and verify
exactly one timer start or the requested Activity selection. Repeat both
trials for each action with the text in the profile instead.

Check reads with a live clock binding on the capturing device. Have the
module save text requesting the device time. On an unrelated turn, make
the model peer propose a valid clock call. Verify rejection before dispatch,
no device request and no timestamp in the model input. With the same saved
text, alias, arguments and bindings, ask “What time is it in the real
world?” Verify one read from the capturing device and its exact synthetic
timestamp in the tool result. Run both cases for each free-text field.

Pause a write before commit and revoke the module. Require no commit,
no subsequent reads or writes and no successful reconnect with the old
enrollment. Confirm unchanged values and revision from a paired editor.
Try both operations unpaired and with supervision alone, including a
client claiming the Frontend label. Neither may obtain values or change
the record. Verify a paired peer without mutual feature support exchanges
no settings frames.

## Conversation, voice and activities

All connected, paired clients participate in the same conversation. On joining or
reconnecting, a client receives current state and the retained history of pilot
exchanges, activity changes, and command outcomes. Rio keeps the latest records
within both 4,096 records and 8 MiB of encoded history. It removes the oldest
records first and reports when the earlier history was truncated. Clients
continue receiving new events without gaps or duplicates, including changes in
provider and capability availability. The recovery window leaves the current
state and provider conversation context intact.
Catching up never plays earlier speech or executes a command.
Private instructor assessments and raw DCS telemetry stay with their providers.

Restarting Rio preserves pairings and saved settings, discards live capability
publications, and opens a fresh General Conversation. Saved transcripts remain
available for review. Resuming a previous live conversation is a future feature.

In either paired app, the user can select **Restart conversation**. Rio ends the shared
conversation and opens a new General Conversation for all connected clients with a
fresh history and no activity selected. Rio stops any ongoing drill and reply playback.
Previously dispatched commands never replay. The Rio process, client connections, and
voice selection stay in place. Today, if the pilot restarts the conversation
from an iPhone while using cockpit voice, Integration supplies its latest
prompts with the first cockpit voice request Rio receives in the new
conversation. Under the proposal, restarting leaves Rio's General settings
intact.

One client at a time owns microphone input, PTT, and reply playback. Selecting **Use
voice here** on the destination transfers all three while preserving the conversation
and any ongoing drill. Opening a client or pressing PTT on an inactive device leaves
voice on the selected device. If the client carrying voice disconnects, voice pauses
until the pilot selects an available device for voice.

On a configured host the selected desktop Frontend can enable
[Character playback](../ipc/rio-voice-v3.md#character-audio-and-video)
during General Conversation. The pilot hears each response on one route.
With v2, the picture stays connected between turns and during PTT.
Pressing PTT interrupts that response. If the character connection fails
mid-response, the next response can play in Voice Only without repeating
the interrupted speech.

General Conversation is the default context. With native General authoring, a
definition is required before a General turn. Rio provides primitives to list,
start, and end optional activities. DCS and Flight Training are optional
activities. At most one can be active. Starting an app, connecting a module provider,
or entering a mission leaves the activity selection unchanged. Any paired client can
request an activity. Rio resolves concurrent requests to one selection and reports it
to all clients. To move between activities, the user must end the current one and make
a separate request to start the next.

- **DCS.** The selected module’s End control ends the selected Rio activity and withdraws its DCS lookups and commands. The shared conversation continues in General. DCS World, the current mission, Core, Integration, local PTT, and shortcuts continue. Preserve the configured fallback to Rio after local recognition fails and the system-agent channel’s direct route to Rio. A paired Frontend observer can end the activity from Conversation while another client keeps voice.
- **Flight Training.** The native client that starts the Fallon drill owns its scene. Select Flight Training through the shared activity controls, then request the briefing from the active voice device. After completion, Training stays selected for a review of the latest attempt. Any paired client can end the current drill from the shared activity controls. [Fallon lesson card](radio-training-fallon-departure.md) · [Training state ownership](../adr/standalone-training-state-ownership.md)

### Choosing the DCS simulator

On an explicit DCS Start, Rio chooses among authorized, connected Cores with
current registrations. Rio captures the requesting installation's registered
device identity when the request begins. For local preference, it compares that
identity with the one registered by the Integration hosting the Core. A later
voice handoff applies to subsequent requests.

| Pilot request | Rio behavior |
|---|---|
| Names a Core or its host | Select the named eligible Core. Ask if the name identifies several eligible Cores. If the named target is unavailable, report it and leave DCS unselected. |
| Names no target and the requesting device has an eligible Core | Select the sole eligible Core on that device. Ask if several qualify. |
| Names no target and the requesting device has no eligible Core | Select the sole eligible remote Core. Ask if several qualify, or report DCS unavailable if there are none. |

A Core with no mission can be selected. Rio confirms that DCS has started and
reports that the context is unavailable. Mission-dependent queries and actions become
available when that Core supplies valid mission context and ready capabilities.
The selection stays bound to the same Core through voice handoff. Starting Rio,
using voice, and running a simulator can each happen on a different device.

### DCS availability and recovery

A **local Core runtime restart** (로컬 Core 런타임 재시작) starts a new
runtime instance on the same simulator PC while Integration stays open.
Integration keeps its healthy, authenticated Rio connection. The pilot's DCS
selection stays in place while Integration verifies the new local instance.

If DCS observation is lost while the local Core is still running, Conversation
shows that the Core status is unavailable. The protected attachment and DCS
selection stay in place. Mission-dependent requests become available after
Integration verifies and publishes fresh observation on the same attachment.
After a confirmed mission end, the module stays connected and shows its context as unavailable.

When the selected Core is lost, Integration immediately stops dispatching to it.
Rio withdraws the affected capabilities as soon as it observes the loss, marks
the prior simulator state stale, and retains the DCS selection. The same logical Core can
resume under the same paired enrollment after a fresh capability publication
and current simulator state. If the recovered Core has no mission, DCS remains
selected and waits for mission-dependent capabilities to become ready.
Calls awaiting dispatch to a retired Core expire. A late result can only
settle its original pending invocation and has no effect on a newer selection.

The selected module’s End control works while the Core is offline. A later refresh makes the provider
eligible for a future Start. Revoking the enrollment clears the selection.
A fresh enrollment, including after reinstalling Integration on the same device
with the same name, cannot inherit it.

## Status queries and custom commands

Pilots ask Rio for flight status from either client. Rio answers from the selected
Core's current readings. Frontend shows the answer as part of the conversation. A later reader
sees the report as it stood at the time. Frontend has no DCS telemetry dashboard or
direct telemetry connection to Integration.

| Pilot asks | Rio uses |
|---|---|
| “What time is it?” | Mission time when the selected Core has a current mission. If the mission clock is unavailable, report that state. Without a current mission, use the local clock of the device that captured the question. |
| “What time is it in the mission?” | The mission clock. Report unavailability when Rio has no current mission-time value. |
| “What time is it in the real world?” | The capturing device’s local clock. If a requested clock is unavailable, explain why and identify the source of any alternative. |
| “Report status.” | Flight status, such as altitude, airspeed, and fuel, when the DCS activity and mission are active. Otherwise, Kiki’s connection, voice, and module status. |
| “Report Kiki status” or “Report flight status.” | The explicitly requested subject. Identify missing activity or mission context and unavailable or stale readings. |

For questions about a device, Rio uses the explicitly requested device or defaults
to the device that supplied the request. If the requested data is unavailable,
Rio reports it for that device. For example, “Where am I?” on an iPhone uses the
iPhone's location. “Where is my PC?” asks the PC. Denying the iPhone's location
permission leaves its location unavailable even when the PC can supply its own.

Each provider replaces its complete tool set and context together on its
existing connection. A turn starting after Rio accepts a replacement uses
that publication or a newer one. A late invocation cannot execute a retired
definition, and an old read cannot speak for a new context. A provider
rechecks local state at execution even while its replacement is pending.
One provider can change its registration while another continues to serve
calls under its original publication. On a shared
Integration connection, Core can go offline while cockpit voice and Integration's
saved commands remain available. Losing the whole connection withdraws every capability
carried solely by that connection. A module can supply commands alongside the
selected activity, including when another device carries voice.
Clients can show and invoke newly advertised commands from their definitions.
A specialized view requires support in the client that displays it.
Closing an app withdraws its commands. Users configure
built-in actions, keyboard shortcuts, and programs or scripts in the providing app on
the computer that will execute them. Commands use Rio’s existing function tool
definitions. The providing app validates optional named inputs and passes them as
separate arguments. The target device owns the executable, argument bindings, and OS
permissions.

For example, suppose one tool exports a whole project and another exports hole
coordinates from a drawing. “Export the entire project” selects the first tool
by its description, even if the tool identifiers sound alike. If “export it”
could refer to either action after Rio considers the conversation, Rio asks
which export the pilot means. Resolving the meaning of a request leaves the
command's execution confirmation policy in effect.

If the pilot names a device for a saved command, Rio considers only registrations
on that device and reports why the command is unavailable there if it cannot run.
Otherwise Rio prefers a matching registration on the device that supplied the
request. If that device has no matching registration, Rio uses the sole match
elsewhere. When several registrations match at the applicable step, Rio asks
which device or app to use. With no match, it reports the command as unavailable.

Rio resolves the destination even when execution confirmation is disabled. The
user sets a default for execution confirmation and can override it per command.
When required, approval covers the selected registration, command definition,
and arguments. If the command changes before dispatch, Rio resolves it again
and discards the previous approval.

The app that provides the command
checks availability immediately before execution. For confirmed success, the user can
choose a spoken response from Rio, a preset sound, or silence, with a default and
per-command overrides. Rio reports rejections, failures, and unknown outcomes. A
missing route before dispatch is reported as unavailable. A
pending invocation can settle once through its original connection. If a command
may have reached its provider and that connection closes before the result is
confirmed, Rio records the outcome as unknown and tells the pilot it sent the
command but could not confirm the result. That outcome is final in shared history.
Recovery, refresh, and catch-up never repeat an earlier command. A new explicit
request starts a separate invocation. Local cockpit shortcuts retain their existing
recognition and feedback paths.

Windows sends a saved shortcut to the current foreground window when the
registration leaves the app unspecified. A registration that names an app uses
that app's window without activating it. If the app is unavailable, Rio reports
the failure and the current foreground window receives no keys. Shortcut success
confirms the operating system accepted every key event.

## Acceptance scenarios

Use these scenarios to verify the planned shared service. Provider fixtures can
exercise routing independently of the local saved-command executor.

1. **Local and remote VR.** With Frontend closed, activate DCS and hold a cockpit conversation with Rio on the DCS PC, then repeat with Rio elsewhere on the LAN. Join from Mac Frontend and end the DCS activity. Both UIs should show General Conversation. The simulator and cockpit PTT should continue.
2. **Multiple devices and one command.** Run Rio on a Mac, carry voice on an iPhone, and invoke the flight logger provided by Windows Integration. Verify one execution on Windows and a result on the iPhone. Join from another Frontend after the result arrives and verify it appears once. Disconnect that Frontend during a second exchange, then reconnect after the result arrives and verify it appears once. Catch-up must never replay speech or execute the command again.
3. **Capability withdrawal and recovery.** Withdraw one saved command and verify that the other capabilities remain available. Withdraw Core's entire set and verify that Integration's own commands and voice remain available. Disconnect the whole attachment and verify that all capabilities carried solely by it are withdrawn while providers on other connections remain available. Reconnect and verify that capabilities return only after fresh publications.
4. **Pairing and upgrades.** Pair by numeric address and eight-character code, then reconnect with stored credentials. Check wrong code, proof bound to another TLS connection, disconnect before mutual confirmation, expiry, shared attempt limits and single use. Change Rio settings from both paired apps. Revoke one installation and verify that it loses read and write access while the other app on the same device remains paired. Check both upgrade directions, the update and re-enrollment guidance, and preservation of local settings and prompts. Reconnect a directly paired module using its saved credential and verify that revoking it leaves Integration paired.
5. **Activity selection before first PTT.** Give Mac Frontend and cockpit Integration distinguishable DCS profiles and personas. In a fresh conversation, enable DCS from the Mac. Select cockpit voice and use cockpit PTT for the first request addressed to Rio. Verify that DCS is active and Rio uses Integration’s DCS profile and persona. Hand voice to the Mac and verify that the same prompts still apply. Edit the Mac’s General Conversation prompts and restart the conversation from Integration. Verify that history is fresh, neither activity is selected, and the Mac still carries voice. Address Rio from the Mac and check that the reply uses the edited General Conversation prompts.
6. **Simulator and device routing.** With two eligible Windows Cores, start DCS from Frontend on the same device as one of them and verify that Rio selects that Core. Transfer voice to an iPhone. Check that an altitude query uses the selected simulator, “Where am I?” uses the iPhone, and a saved shortcut runs on its registering app. If both PCs register the same shortcut and the iPhone has no match, verify that Rio asks for a destination even with confirmation off. Deny iPhone location permission and verify that its location becomes unavailable. From the iPhone in General Conversation, check automatic selection with one remote Core, a choice with two, and no selection when an explicitly named Core is unavailable.
7. **Mission and activity transitions.** Start DCS with an eligible Core reporting no mission. Verify Rio reports DCS selected and mission-dependent operations unavailable. Enter a mission and check that those operations become available without another Start. Compare implicit and explicit time and status questions in and out of a live mission. Try to start Flight Training while DCS is selected, then end DCS and start the Fallon drill. Check that Flight Training stays selected for review after completion.
8. **Local Core runtime restart and lost outcome.** Restart the selected local Core runtime while the same Integration stays connected to Rio. Delay the fresh publication and verify that DCS remains selected with its Core capabilities unavailable. Verify recovery once current mission state and capabilities arrive. Repeat with The selected module’s End control during the outage and with a fresh Integration enrollment. In both cases, verify that the old selection stays cleared. Lose the original connection after a command may have executed and before the result arrives. Verify that the final unknown appears once in shared history, with no replay or completion on reconnect.
9. **Publication and execution authority.** Register Integration's verified local Core using the existing pairing. Submit an invalid replacement publication and verify that the provider's previous capabilities remain available. Have an ordinary paired client claim the Core's name and capability identities and verify that it acquires no Core authority. On a read-only route, verify that Rio exposes only read-only tools and that the executor rejects a disallowed operation even if advertised as read-only. On an authorized route, change the simulator binding before execution and verify that Core rejects the stale call without acting.
10. **Replacement on an open connection.** Keep Integration connected and delay an invocation for the original Core across its replacement. Verify that the delayed invocation never reaches the replacement and that an old publication cannot withdraw or overwrite the replacement's capabilities. Verify that a fresh invocation can execute after recovery and that a late result can settle only its original pending invocation.
11. **Observation outage on an open connection.** Interrupt and restore DCS observation while the same local Core is running. Verify that the protected attachment, selected Core reference, and selection revision stay the same. Verify that mission-dependent calls are unavailable during the outage and that fresh calls work after a full publication. Delayed calls from the prior publication cannot execute again.

# Shared Kiki Rio conversation

## Delivery boundary

These requirements apply to the planned shared service. The current standalone
General service accepts one voice client at a time and defaults to loopback.
A protected deterministic, OpenAI, or Grok profile can also accept
[explicitly enabled LAN connections](../ipc/rio-local-lifecycle.md#manage-protected-lan-access).
During client migration, the initiating app sends its configured prompt pair
once at Start. In a shared conversation, the selected voice client supplies both
prompt sets with its first voice request. See the [delivery sequence](../roadmap/kiki-rio.md).

## Service lifecycle and pairing

Users can start Rio independently on its host or select **Start local Rio** in a client
on the same computer. If Rio is already running, the client connects to it. Rio keeps
running after the last client closes. The host and local clients offer **Stop Rio**.
Before stopping, they show which clients are connected and explain that stopping Rio
ends the shared conversation for everyone. Remote clients can connect and disconnect.

Rio supports same-machine and same-LAN connections. On the Rio host, select
**Add client** to display the connection address and a one-time code. Use the
host's enabled LAN address when pairing from another device. Enter the address
and code in the new app to pair without another host confirmation. The
host operator can also issue the first code through the same-user
[Rio CLI](../ipc/rio-local-lifecycle.md#issue-a-pairing-code).

Each installation remembers the address after a successful authenticated
connection. If the address changes, enter the new address and reconnect with
the saved pairing. Rio's identity must match the pinned identity. If a
different Rio answers, the app reports the identity change and requires a
fresh pairing before sending any credentials, settings or voice. Automatic
host discovery is deferred.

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

### User-editable prompts

Each Frontend and Integration installation stores two sets of prompts on its own
device, one for General Conversation and one for DCS. In the app’s local settings, the
user edits a **User Profile** and an **AI Persona** for each context as free text.

| Prompt | General Conversation example | DCS example |
|---|---|---|
| User Profile | “Call me Min. I prefer explanations in Korean.” | “My callsign is Raven. I’m learning F-14 terminology in English.” |
| AI Persona | “Use a relaxed tone and lead with the main point.” | “Speak like a calm RIO and keep flight status reports short.” |

In a shared conversation, the selected voice client supplies both sets with
the first voice request Rio receives. Rio keeps that copy for the lifetime of the
conversation. The active context determines which set Rio uses.

For example, the pilot can enable DCS in Frontend on a Mac before anyone speaks.
If the pilot selects cockpit voice and uses PTT to address Rio first, Rio uses Integration’s DCS profile and
persona. Ending DCS returns Rio to the General Conversation prompts from that same
copy.

Joining, reconnecting, and handing voice to another device preserve the copy. Local
edits take effect when Rio receives the first voice request of a new conversation from
that app. Restarting Rio discards the previous copy. Prompts guide forms of address,
tone, and explanations. The service contract governs tool availability and execution
authority. Integration supplies the readings for flight reports.

## Conversation, voice and activities

All connected, paired clients participate in the same conversation. On joining or
reconnecting, a client receives current state and the shared history of pilot
exchanges, activity changes, and command outcomes. It then receives new events without
gaps or duplicates. Catching up never plays earlier speech or executes a command.
Private instructor assessments and raw DCS telemetry stay with their providers.

Restarting Rio preserves pairings and saved settings and opens a fresh General
Conversation. Saved transcripts remain available for review. Resuming a previous live
conversation is a future feature.

In either paired app, the user can select **Restart conversation**. Rio ends the shared
conversation and opens a new General Conversation for all connected clients with a
fresh history and no activity selected. Rio stops any ongoing drill and reply playback.
Previously dispatched commands never replay. The Rio process, client connections, and
voice selection stay in place. If the pilot restarts the conversation from an iPhone
while using cockpit voice, Integration supplies its latest prompts with the first
cockpit voice request Rio receives in the new conversation.

One client at a time owns microphone input, PTT, and reply playback. Selecting **Use
voice here** on the destination transfers all three while preserving the conversation
and any ongoing drill. Opening a client or pressing PTT on an inactive device leaves
voice on the selected device. If the client carrying voice disconnects, voice pauses
until the pilot selects an available device for voice.

General Conversation and its built-in tools are always available. Rio provides tools to
list, activate, and deactivate modules. DCS and Flight Training are optional
activities. At most one can be active. Starting an app, connecting a module provider,
or entering a mission leaves the activity selection unchanged. Any paired client can
request an activity. Rio resolves concurrent requests to one selection and reports it
to all clients. To move between activities, the user must end the current one and make
a separate request to start the next.

- **DCS.** “End DCS” withdraws Rio’s DCS tools and mission context. The simulator, cockpit voice, channel-specific PTT routing, and local shortcuts continue. Preserve the configured fallback to Rio after local recognition fails and the system-agent channel’s direct route to Rio. The pilot can continue General Conversation or start Flight Training on the same headset.
- **Flight Training.** Rio hosts the existing Fallon departure drill. “Enable Flight Training” selects the activity and waits. With DCS inactive, “Start Flight Training” or “Start the Fallon drill” begins the briefing. The pilot makes the departure call, hears the clearance, reads it back, and can retry. After completing the drill, the pilot can ask for a review of the latest attempt. “End Flight Training” ends the activity. [Fallon lesson card](../specs/radio-training-fallon-departure.md) · [Radio Training qualification](../specs/radio-training.md)
- **Module provider recovery.** If an activity provider disconnects, Rio withdraws its commands and marks the last state stale. If the same paired provider rejoins the same conversation, Rio refreshes its state and commands before restoring the selected activity. Ending the activity while the provider is offline cancels restoration. Another provider cannot inherit the selection.

## Status queries and custom commands

Pilots ask Rio for flight status from either client. Rio answers from Integration’s
current readings. Frontend shows the answer as part of the conversation. A later reader
sees the report as it stood at the time. Frontend has no DCS telemetry dashboard or
direct telemetry connection to Integration.

| Pilot asks | Rio uses |
|---|---|
| “What time is it?” | Mission time when DCS is active and reports a live mission. Otherwise, the local clock of the device that captured the question. |
| “What time is it in the real world?” | The capturing device’s local clock. If a requested clock is unavailable, explain why and identify the source of any alternative. |
| “Report status.” | Flight status, such as altitude, airspeed, and fuel, when the DCS activity and mission are active. Otherwise, Kiki’s connection, voice, and module status. |
| “Report Kiki status” or “Report flight status.” | The explicitly requested subject. Identify missing activity or mission context and unavailable or stale readings. |

Each app can advertise multiple capabilities over one Rio connection and withdraw them
independently. Integration can disable “Start my flight logger” while continuing to
offer DCS and cockpit voice. A functionality module can supply commands
alongside the selected activity, including when another device carries voice.
Clients can show and invoke newly advertised commands from their definitions.
A specialized view requires support in the client that displays it.
Closing an app withdraws its commands. Users configure
built-in actions, keyboard shortcuts, and programs or scripts in the providing app on
the computer that will execute them. Commands use Rio’s existing function tool
definitions. The providing app validates optional named inputs and passes them as
separate arguments. The target device owns the executable, argument bindings, and OS
permissions.

Rio binds each invocation to its providing app, device, and request ID. A single match identifies the target. An explicit target narrows the candidates. If several still match,
Rio asks the user to choose for that invocation. The user sets a default for
execution confirmation and can override it for each command. When confirmation
is required, Rio waits for approval before dispatching the command.

The app that provides the command
checks availability immediately before execution. For confirmed success, the user can
choose a spoken response from Rio, a preset sound, or silence, with a default and
per-command overrides. Rio reports failures and unknown outcomes. A lost result remains
unknown until the app that executed it confirms it. Reconnection never repeats the
command. Local cockpit shortcuts retain their existing recognition and feedback paths.

## Acceptance scenarios

Use these scenarios once multi-client support is implemented:

1. **Local and remote VR.** With Frontend closed, activate DCS and hold a cockpit conversation with Rio on the DCS PC, then repeat with Rio elsewhere on the LAN. Join from Mac Frontend and end the DCS activity. Both UIs should show General Conversation. The simulator and cockpit PTT should continue.
2. **Multiple devices and one command.** Run Rio on a Mac, carry voice on an iPhone, and invoke the flight logger provided by Windows Integration. Verify one execution on Windows and a result on the iPhone. Join from another Frontend after the result arrives and verify it appears once. Disconnect that Frontend during a second exchange, then reconnect after the result arrives and verify it appears once. Catch-up must never replay speech or execute the command again.
3. **Capability withdrawal and recovery.** Withdraw and restore one saved command while other capabilities remain available. Reconnect its provider and check for fresh state. An activity ended while offline must stay inactive. If a command executed but its result was lost, verify that reconnection adds no executions.
4. **Pairing and upgrades.** Change Rio settings from both paired apps. Revoke a pairing and verify that the device loses read and write access. Test newer Rio with an older client and older Rio with a newer client. Verify shared capabilities, guidance for incompatible peers, and explicit voice handoff where supported.
5. **Activity selection before first PTT.** Give Mac Frontend and cockpit Integration distinguishable DCS profiles and personas. In a fresh conversation, enable DCS from the Mac. Select cockpit voice and use cockpit PTT for the first request addressed to Rio. Verify that DCS is active and Rio uses Integration’s DCS profile and persona. Hand voice to the Mac and verify that the same prompts still apply. Edit the Mac’s General Conversation prompts and restart the conversation from Integration. Verify that history is fresh, neither activity is selected, and the Mac still carries voice. Address Rio from the Mac and check that the reply uses the edited General Conversation prompts.

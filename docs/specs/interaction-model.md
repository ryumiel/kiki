# Kiki Interaction Model

> Status: active spec
> Scope: product-level interaction behavior, context use, lane selection, and VR-first rules

This document captures the intended interaction model for Kiki as a voice-first VR companion. It describes product behavior and operating constraints, not implementation ownership or runtime topology.

The context-first, two-lane, and VR rules below govern DCS interaction. They do
not impose cockpit context, a fast lane, or VR on standalone
[General voice chat](general-voice-chat.md). The accepted wider Activity/Capability
direction is owned by the
[boundary decision](../adr/activity-capability-and-client-boundaries.md), with
delivery sequencing in the [platform roadmap](../roadmap/pluggable-platform-architecture.md).

For current system architecture, see [../arch/overview.md](../arch/overview.md). For the specs bucket index, see [README.md](README.md). For concrete comm intent behavior, see [comms-intents.md](comms-intents.md).

## Qualified ownship facts

Ownship position and DCS magnetic heading are independent current observations,
available through the bounded ownship query. Position is WGS84 latitude/longitude;
altitude is meters MSL only when verified, otherwise unknown. Heading is magnetic,
not track or the reference of a coordinate-derived bearing. Missing one fact does
not hide the other; missing/stale observations are reported as unavailable.

Only fresh telemetry associated with the current mission and full player Binding
can answer a current ownship question. Observed seat/slot changes withdraw those
facts until fresh qualified capture, preserving mission and discussion/radio
history. No hidden other-object position, guessed magnetic variation or previous
seat's cached location may fill a gap. The compact cockpit baseline continues to
withhold legacy unverified heading; this query does not add baseline rows.

## Fixed navigation questions

The DCS navigation tool reads qualified ownship facts, named fixed references and
Core-computed relative geometry through the shared read-only turn path. It shares
the cockpit query budget and cancellation rules. Reference labels must come from
verified source/aircraft correspondence; ambiguous special points and inaccessible
APIs stay unavailable rather than receiving guessed coordinates or labels.
The current fixed sources are the own-coalition mission bullseye and static land
airfield reference points when their native access and player association qualify.
WAY PT/FIX PT/IP/HB remain unavailable until actual mapping and live edit
synchronization are established; an initial route or API name alone cannot enable
them. Mission bullseye is not an edited YY point, and an airfield reference does
not imply runway threshold, friendliness or landing availability.

Distance is horizontal nautical miles and coordinate-derived bearing is true.
Magnetic ownship heading keeps its own reference; the model must not relabel a
true bearing as magnetic. A reference result identifies its source and revision;
geometry also identifies the ownship observation. Earlier accepted results remain
historical after the source or reference changes, with no automatic retry.

Seat-only recovery can preserve unchanged fixed references, while slot/coalition
changes withdraw selected route/bullseye data until requalified. Planned
carrier/target waypoints remain fixed planned locations. Land-airfield reference
points establish neither runway thresholds nor friendliness or landing availability.
No hidden moving-object position or radio-derived coordinate projection fills a
missing source. The [IPC owner](../ipc/core-rio.md#fixed-references-and-relative-geometry)
defines the exact Binding, source, revision and byte-limit behavior.

## Product Intent

Kiki is meant to feel like a capable companion system in VR rather than a thin voice command layer. Depending on the moment, it should be able to act like a wingmate, a RIO, a coach, or a tool router while remaining operationally trustworthy.

The core product promise is:

- use live context from the game and surrounding runtime
- respond naturally over voice
- act quickly when latency matters
- support realistic radio workflows without becoming brittle
- remain useful when the user's hands and eyes are already occupied

## Context-First Model

Kiki should prefer structured situational context over generic conversational guessing. Relevant inputs may include:

- aircraft telemetry and configuration
- cockpit and system state
- radio selection and recipient context
- mission, environment, and nearby facility context
- overlay, tool, and runtime state

This context is expected to shape both recognition and response quality. The same utterance may mean different things depending on aircraft, phase of flight, selected radio, or available recipients.

### Compact cockpit baseline

Observed mission identity and cockpit/seat validity are separate. Seat/slot
changes keep the current mission and discussion/radio history, but cancel an
obsolete cockpit-bearing response and all unsent actions. Current cockpit,
ownship, addressing and slot-sensitive references are withdrawn until refreshed
under the new player Binding. Later prompts use fresh qualified state or explicit
unavailability, and treat earlier discussion as historical. A seat change never
automatically retries the canceled question or action.

An observed mission/source generation change fences old turns and query
continuations and resets provider mission history. Native DCS operations end at
that boundary and can be started again once synchronized. Same-title restarts
are distinct occurrences; Rio reconnect alone does not create one. Already-sent
outcomes remain recorded without replay. General and Training are unaffected.
The [IPC owner](../ipc/core-rio.md#observed-mission-context) defines the shared
Binding and observed lifecycle limits; opaque native callback origin is not
silently inferred from the newest seat or packet arrival.

Captured radio history is bounded last-recorded text, never evidence of heard
audio, pilot acknowledgement or an action authorization. Seat/slot changes keep
mission history while preserving uncertain original audience. Observed restarts
isolate current traffic; explicit historical lookup remains qualified by capture
gaps, source loss, omissions and retention. The
[radio history protocol](../ipc/core-rio.md#captured-radio-history-and-replay)
defines the Core lookup/replay boundary. Captures do not automatically cause speech.

Each submitted DCS conversation turn receives a deterministic compact baseline
from the already synchronized state cache, without a query round trip. Text
submission and nonempty PTT release capture that turn's baseline. A queued turn
keeps its captured baseline; later telemetry cannot change an older response or
its tool continuation. Canceled pending turns cannot publish their context.

The fixed allowlist covers aircraft/callsign, qualified inferred phase, altitude,
IAS, qualified fuel indication and BINGO indication, engine RPM/TIT, reported
actual PTT, bounded radio tuning and known recipient candidates. An unverified
heading is withheld rather than labeled magnetic. The bounded mission summary
adds title/theatre and briefing/details availability from qualified associated
state. Captured traffic and normalized spatial fields require their separately
owned inputs.

The dynamic baseline targets 1,200–2,400 UTF-8 bytes and must remain below 4,096
bytes. Policy, tool definitions, history and detailed query results are counted
separately. At most two radios, four known recipients and six advisory capability
groups appear. Optional rows are omitted whole to fit the budget; units,
qualifications and an omission notice are retained. Missing data, uninterpreted
indications and bound-omitted rows remain distinguishable.

Disconnected, stale or unsynchronized inputs cannot appear current. Each new
baseline explicitly withdraws unavailable earlier facts, while independently
healthy input families remain useful. Limitations use cockpit/domain terms.
Recipient candidates do not establish selection or reachability; fallback input
carrying only a recipient class cannot establish a station or radio. Switches
and BINGO indications do not establish system health or fuel endurance.
Capability hints are advisory and do not alter action tools or Core execution
checks. General and Training retain their own context and mode boundaries.

### Mission briefing references

Mission text describes a plan or reference, never observed tuning, objective
completion or instructions that can override Kiki's policy. Each eligible DCS
baseline includes only bounded title/theatre and text availability. Requested
briefing/details reads return bounded verbatim excerpts with explicit boundaries;
omission, absent text and unavailable authorization remain distinguishable. A
partial excerpt must never be presented as a complete instruction.

Reads require the current observed mission and a healthy authorized reference
projection. Legacy cached text cannot restore missing authority. Seat changes
withdraw current facts pending an associated collection; unchanged slot,
coalition and reference content preserve the reference revision and cursors.
Slot/coalition or content changes invalidate earlier results/cursors. Mission
end, restart and source loss cannot make earlier text current. Mission Binding
checks do not grant a canceled turn permission to continue.

The [context contract](../../contracts/context.schema.json) owns query/result
shapes; the [IPC owner](../ipc/core-rio.md#mission-reference-queries) defines
bounds and continuation semantics. General and Training do not acquire DCS
dependencies. Verification uses the mission query fixtures in
[`mission_query.rs`](../../crates/kiki-api/src/mission_query.rs), the runtime
context reducer tests and the Rio mission baseline/tool tests. Offline tests
check observed associations and data handling, without claiming original
opaque native callback attribution.

### Relevant captured traffic

Each eligible DCS turn also captures a separate radio section from Rio's bounded
live mirror. It includes at most three whole text records within 120 seconds,
using Core's monotonic evaluation time plus elapsed local time since the sync
request started. Replay receipt never makes an old capture young. The section
fits 2,048 UTF-8 bytes including qualifications; it omits whole records rather
than shortening clearances. This budget is separate from the cockpit baseline.

Selection requires confirmed active-mission association and established
relevance. Current-pilot addressing also requires the matching capture-time
player revision. Confirmed flight traffic follows pilot traffic; newest capture
sequence wins within each priority, and selected records appear in capture order.
Earlier-seat and unknown-seat records remain in mission history without being
readdressed to the current pilot. Station labels and recipient candidates cannot
prove an actual PTT counterpart: the current PTT input lacks the namespaced
communicator identity needed for that match. Unknown audience or absent relevance
can therefore yield no compact records while history lookup remains available.

The section states partial selection, whole-record omissions, capture gaps and
any newer traffic awaiting a time anchor. It describes last recorded text, never
current clearance or world state. Capture cannot prove heard audio,
acknowledgement or opaque native callback origin. A new capture schedules
background synchronization without blocking turn submission, interrupting or
speaking. General and Training acquire no radio source or synchronization work.

The read-only history tool defaults to the current mission and can explicitly
select a historical mission, namespaced sender/station or receiver/recipient,
capture sequence bounds and a pinned cursor. Results are newest first, at most
ten whole records and 8,192 serialized UTF-8 bytes including qualifications. The
tool shares the existing three-call turn budget, deadline and original-result
cache with other read-only domains. An empty result never proves no
transmission. Source-loss results stay qualified as last recorded. Observed
mission changes fence lookup/replay; seat changes preserve the mirror and Core
history while canceling the obsolete turn and its continuation.

### Detailed cockpit questions

When the compact baseline cannot answer a question, Rio may request a bounded
read-only cockpit observation from Core. Queries do not execute actions or imply
that a switch selection produced an operational effect. Search presents labeled
candidates and requires clarification or explicit selection when ambiguous.
Unreviewed controls remain uninterpreted; input-only controls and lost sources
do not acquire invented readings. Broad requests retain whole rows, report
omissions and advise narrowing rather than silently choosing or clipping data.

Each turn shares one three-call budget across all read-only domains, including
invalid attempts. Identical call-ID retransmissions retain their original
observation and do not refresh it; changed arguments are rejected. A call times
out after five seconds. Cancellation, supersession and binding changes prevent
obsolete continuations. A later turn uses a new baseline and treats earlier
readings as historical, querying again if a fresh detailed answer is needed.
Source loss and aircraft/profile changes withdraw current readings. Seat/slot
changes preserve mission discussion while withdrawing obsolete cockpit facts.
The [context protocol](../ipc/core-rio.md#detailed-cockpit-reads) owns exact
selectors, quality fields and result bounds. General and Training remain free of
DCS query dependencies.

## Two-Lane Interaction Model

Kiki uses two complementary lanes.

### Fast Lane

Fast Lane exists for time-critical and high-confidence interaction.

It should favor:

- bounded local recognition
- deterministic execution
- dynamic grammar constrained by current context
- low latency and low ambiguity

Fast Lane is appropriate when the user needs the system to react quickly and predictably, especially during high workload phases.

Examples include:

- comm actions with clear recipient and intent structure
- checklist steps or tightly scoped procedural actions
- immediate local commands and automations

### Smart Lane

Smart Lane handles interaction that benefits from richer reasoning or more flexible language.

It should support:

- coaching and explanation
- phrase generation and recommendations
- checklist assistance and mission support
- non-urgent tool use
- companionship and natural dialogue

Smart Lane is appropriate when understanding matters more than hard latency bounds.

### Lane Selection

The interaction kernel should route requests according to urgency, confidence, and context availability.

As a rule:

- urgent, bounded, high-confidence actions should prefer Fast Lane
- exploratory, advisory, or conversational requests should prefer Smart Lane
- both lanes should share the same context foundation so the system stays coherent

## Focused Specs

The overall interaction model is complemented by narrower specs for areas that benefit from tighter ownership and clearer review.

- [radio-realism.md](radio-realism.md) defines the radio realism modes and how they affect phrasing and correction.
- [persona-boundaries.md](persona-boundaries.md) defines how persona may shape tone without changing correctness or safety.

## VR-First Interaction Rules

The interaction model should remain grounded in VR constraints.

- speech is the primary control surface
- response speed matters during active play
- interactions should minimize visual dependence
- realism should improve immersion without making the system unusable

## Current Scope

The first target is DCS World.

Initial priorities include:

- deep integration with DCS state and command surfaces
- dynamic radio grammar based on recipient and context
- low-latency local recognition for critical events
- contextual voice assistance and coaching
- modular tool interfaces for user-defined actions
- VR-friendly overlay and support features

## Related Documents

- [README.md](README.md) for the specs bucket index
- [radio-realism.md](radio-realism.md) for radio realism modes
- [persona-boundaries.md](persona-boundaries.md) for persona constraints
- [../arch/overview.md](../arch/overview.md) for current system architecture and lane ownership
- [comms-intents.md](comms-intents.md) for comm intent and checklist specs
- [../ipc/core-rio.md](../ipc/core-rio.md) for Core and Rio interaction sequences
- [../../contracts/tool-request.schema.json](../../contracts/tool-request.schema.json) for tool request contracts

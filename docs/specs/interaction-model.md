# Kiki Interaction Model

> Status: active spec
> Scope: product-level interaction behavior, context use, lane selection, and VR-first rules

This document captures the intended interaction model for Kiki as a voice-first VR companion. It describes product behavior and operating constraints, not implementation ownership or runtime topology.

The context-first, two-lane, and VR rules below govern DCS interaction. They do
not impose cockpit context, a fast lane, or VR on standalone
[General voice chat](general-voice-chat.md). The accepted wider Activity/Capability
direction is owned by the
[boundary decision](../adr/activity-capability-and-client-boundaries.md).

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

### What reaches the first model request

The [voice protocol](../ipc/rio-voice-v3.md#configured-dcs-turns) distinguishes
input completion from microphone admission and provider commit. Today the
[voice service](../../kiki-rio/internal/voice/server.go) admits a start,
can stage audio and composes the turn in `queueTransition(providerCommit)`.
The [session](../../kiki-rio/internal/voice/session.go) checks the utterance
ID and nonzero final sample count on `utterance_end` before submission.
For streaming input, that submission queues the commit. Provider delivery
can follow later. None of these voice paths establishes a general text UI.

| Current entry | Automatic evidence and timing | Further questions and missing evidence |
| --- | --- | --- |
| [Registered client Activity](../ipc/rio-voice-v3.md#client-provided-activity), selected and started, then voice | At commit, [clientActivityTurn](../../kiki-rio/internal/voice/client_activity.go) captures the active scope revision and quotes nonempty owner detail alongside the definition's instructions. | Use offered owner reads. Empty detail supplies no facts. A retired scope cannot support an answer. |
| [Integration Core Activity](../../kiki-rio/README.md#configured-dcs-route), supervised or paired relay | Start records routing and a flight binding, including during [pending interruption](../../kiki-rio/internal/voice/interruption.go). At commit [Rio](../../kiki-rio/internal/voice/publication_turn.go) checks the binding and adds [Activity defaults](#activity-defaults-and-input-specific-observations). Only a tree without an aircraft field or a path without a World Model can supply aircraft through [display data](../../crates/kiki-runtime/src/application/integration/activity.rs). | Use published reads for flight details. Without a verified source, acknowledge the gap and withhold dependent actions. |
| Separate DCS [test fixture](../../kiki-rio/internal/voice/dcs_core_tools_test.go), former direct Core route | [Composition](../../kiki-rio/internal/voice/dcs_composition.go) passes the start snapshot and current binding to [Core turn admission](../../kiki-rio/internal/coremodule/turn.go) at commit. Instructions include routing and admitted cockpit identity. | Catalog reads require valid evidence. Without it, do not assert cockpit facts. The retired `--connect-core` option is no product entry point. |

Core collects observations, verifies their sources and validity and computes
domain values. As [ADR-018](../adr/bios-telemetry-state-ownership.md) and the
[runtime overview](../arch/overview.md#persistent-runtime-orchestration)
specify, `kiki-api::WorldModel` owns the single authoritative `snapshot_v2`.
`CoreRuntime` keeps no copy. [Integration](../arch/rio-boundary.md#world-model-consumers)
forwards the allowed subset without reconstructing observations or maintaining
its own World Model. The Activity declares its defaults and channel mapping.

PTT supplies input and the transmit route chosen at press. Local speech
recognition stays in place. Release signals input completion.
If a retune withdraws the
route, discard the affected input. On the publishing connection, Integration
[sends changes it has acquired before completion](../ipc/rio-voice-v3.md#input-completion-and-scope)
even within the ordinary Delta interval. Core may have updated the World
Model without Integration acquiring that update. Rio fixes the first request
when it processes release or text submission, using the latest valid
observations already applied in scope. A separate input device keeps its
own PTT and recipient hints and the selected Core's common observations.
Omit the roster because radio indexes are local to the publisher.

### Activity defaults and input-specific observations

The [shared DCS input path](../../kiki-rio/internal/voice/dcs_composition.go)
copies observations at input completion without a tool round trip. Verify
real shared PTT and inject synthetic text submission at the same completion
point. Dedicated Feedback submission does not exercise this path.

The Activity owner defines meanings and units in the
[World Model definition](world-model-observations.md#register-a-definition).
Its optional `context` list references leaf IDs for interpreting every input.
Reject registration with an undefined ID. A defined field without a valid
observation leaves registration intact. Omit its value for that turn and
acknowledge uncertainty if asked. Never substitute a neighboring field.
Rio associates the active Activity, session and history with each input and
enforces scope and size limits. Owners need not resend summaries. Observations
are reference data. Neither IDs nor values can select an Instruction document,
authorize a tool or start monitoring.

Replay the [shared DCS fixture](world-model-observations.md#shared-dcs-baseline)
without radio input. Keep the definition, observations, permitted reads and
condition registrations identical. These lists illustrate selection only.

| Default list | First request adds |
| --- | --- |
| Shared DCS `[aircraft, seat, power, wow]` | Type1, seat 0, estimated power on, weight on wheels false |
| Test selection `[flight.altitude, power]` | 1,200 ft and estimated power on. With expired altitude evidence only the estimate remains. |
| Absent or empty | No common Activity fields. Input-specific rules still apply. |

Repeat with estimated power off and WOW true, then with both sources
unavailable. Expect the two qualified values, then neither. Adding an
undefined `flight.speed` instead fails registration before any turn.

Hold a provider instruction write after completion with estimated power on
and WOW false. Invalidate power, restore it to off and update WOW to true
without a break. The held write keeps WOW false and omits power. The next
input gets off and true. Repeat before a tool continuation. Follow the
[submission rules](../ipc/rio-voice-v3.md#input-completion-and-scope) for
instructions already sent and for withdrawal of the publication itself.

Other Activities choose their own list. For shared DCS, request altitude,
fuel, destination ETA, warnings and mission time only through allowed reads.
Fuel can support both a query and a registered condition without entering
the defaults. Flight phase is outside this delivery.

Ask “Which seat am I in and how high are we?” in each independent case.
Keep aircraft, power and WOW fixed. Use a fresh scope for a seat change.

| Evidence at completion | First request | Authorized altitude read at call time |
| --- | --- | --- |
| A, seat 0 and 1,200 ft | Four defaults with seat 0, no altitude | 950 ft if it fell to 950 after completion |
| B, seat 1 and 1,200 ft | Only the seat changes to 1 | 1,200 ft if unchanged |
| Seat unknown and altitude source missing | Three defaults, no inferred seat | Report both limitations. Never reuse A's result. |

#### Radio candidates for one input

The owner separately maps the transmit route to a complete channel roster.
Copy callsign and category pairs from that channel alone at completion.
For channel 1 the fixture gives A (tower) and B (crew). Addressing B
leaves both candidates in the request. The model uses the utterance and
conversation to identify the addressee and asks the user when uncertain.
A Core-filled recipient, a single candidate or list order cannot establish
user selection. Channel 2's D stays out. Neither candidate evidence nor
model inference grants transmission rights or changes routing.

Keep press-time route hints separate from the observed roster. A radio
index identifies a position, not a frequency across retunes. When a roster
is present, omit the press frequency from the model request. For example,
a fresh press on TX1 at 252 MHz can carry an automatic hint for Jester
while Rio still has only Old for that position. Show Jester as an input
hint and Old as the sole observed candidate. Do not assign Old to 252 MHz
or add Jester to the roster. Once Rio applies a replacement with Jester,
the next input uses that replacement.

| Input evidence | First request |
| --- | --- |
| Confirmed empty or one A | Empty list or full singleton respectively |
| Unknown coverage or unmatched route | Omit the list. Do not claim zero. |
| Class only or no radio information | Keep only the class or omit radio context respectively |
| Canceled input | Discard its copy, keep the World Model roster |

Count serialized UTF-8 bytes including units, qualifications and escaping.
Check each selection against Rio's 8,192-byte budget for escaped input
data and guidance. Test exactly at the configured maximum and one byte over. Reject an oversized projection
as evidence of a complete answer. Replay a roster longer
than four both within and beyond the applicable limits. Check the complete
observation frame including LF against the [65,536-byte line limit](../../kiki-rio/internal/voice/wire.go)
and the first request separately against its provider limit. The utterance
frame size must stay independent of roster length. Within bounds require
every pair. If the whole list cannot fit, report the limitation and never
present a prefix as complete. The separate summary's four-recipient cap
does not apply here.

### Separate DCS summary requirement

Preserve the [separate audio path's release guarantee](../ipc/desktop-rio-audio.md#conversation-control-boundary).
The fixture's identity
alone does not demonstrate the full summary. Shared DCS follows the Activity
selection above. Restoring a direct product route is outside
[#1284](https://github.com/ryumiel/kiki/issues/1284).

Each turn on that path requires a deterministic compact baseline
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
completion or instructions that can override Kiki's policy. The separate DCS
summary includes only bounded title/theatre and text availability for mission
references. Shared DCS omits these from its defaults. Requested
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

## One-shot spatial questions

When the user looks at cup A and asks “Where is that cup?”, the first press
selects **which track to follow** and the lookup determines **where the cup
was observed**. This example assumes the tracker distinguishes cups A and B.

1. On the first input of an utterance, the [protected PTT path](../../crates/kiki-runtime/src/ptt/event_loop/direct.rs)
   calls `pin_spatial_focus`. Turning toward cup B can move the marker to B
   without changing the pinned track ID. Inputs without a successful pin
   have no such guarantee.
2. For General, [Rio](../../kiki-rio/internal/voice/dcs_composition.go) uses
   [generalSpatialCatalog](../../kiki-rio/internal/voice/publication_turn.go)
   to offer `read_selected_object` when available. Answer from the
   [observation of A at lookup](../ipc/spatial.md#conversation).
3. If A moves again after the result arrives, even before the first word,
   use the returned position. If the marker moves during playback, finish
   the answer. Neither update triggers a retry, interruption or automatic
   correction. A new question uses fresh evidence.

The same timing applies to a valid DCS snapshot or tool result of 5,000 ft.
If altitude reaches 5,100 ft before speech starts or during playback, finish
the 5,000 ft answer. Ordinary samples leave the answer intact. Existing rules
for invalid evidence, revoked access, user interruption and session end still
apply. Continuous monitoring requires a separate request, such as a
[condition alert](#condition-alerts).

## Condition alerts

In the shared DCS interaction, “how much fuel is left?” is a single read.
“Tell me at 2,000 pounds” asks Rio to watch the current aircraft. See the
[shared relay](../ipc/rio-voice-v3.md#dcs-core-relay) for delivery.

### Registration and lifetime

Keep watches, baselines, first matches and pending speech in memory for
one Rio voice operation. Require the same verified owner, Core instance,
mission run, player, seat and Activity throughout that operation. Suspend
affected evaluation while identity or observations are uncertain. Resume
only after [scope and sample validation](world-model-observations.md).
A matching destination or mission name alone cannot establish continuity.
End the old watches and discard pending speech on scope change or end.

Offer `set_condition_alert` and `cancel_condition_alert` whenever the
Activity supports them and the caller is authorized, even before the
first Snapshot or during resynchronization. Recheck current action
authority on every create, change and cancellation. Check ownership of
the alert ID on change and cancellation. Receiving observations grants
neither action authority nor model access to the monitored fields.

| Call in the current operation | Expected result |
| --- | --- |
| Set before the first Snapshot, then receive qualifying fuel | Return `unavailable`. Register nothing later and speak zero times. |
| Change 2,000 to 1,500 lb during reconnect without current data | Return `unavailable`. Keep the original watch. Recovery at 1,900 lb triggers it once. |
| Cancel that watch instead while disconnected from observations | With authority and ownership verified, discard the watch and any pending speech. Recovery at 1,900 lb produces zero alerts. |
| Set ETA for known A with no valid estimate | Succeed and wait for A. The first valid estimate within the threshold triggers once. |
| Lose call authority while samples remain valid | Reject creation, change and cancellation without applying the requested mutation. |

### Evaluation and delivery

Use only valid, ordered observations Rio applies from the verified source.
Preserve the units, target identity, sample order, validity and continuity
of each input. Evaluate on registration or successful replacement and
on relevant updates. No minimum duration or model call per sample is
required.

| Watch | Minimum input and test |
| --- | --- |
| Fuel | Compare current ownship total in pounds with the requested pounds. At or below the threshold, fire once. |
| ETA | Resolve an explicit ID, unique label or current selection to a stable destination ID at registration. Compare that ID’s Core estimate in minutes times 60 with the requested seconds. Fire once at or below the threshold. Changing the watch leaves steering alone. |
| New warnings | Keep a Boolean baseline per warning ID. First valid ON or OFF is silent. Announce OFF → ON once. Require an observed clear before another activation. Missing evidence cannot establish OFF. |

Keep the first qualifying one-shot sample through a full queue, a pilot
turn or a verified same-scope reconnect. Stop matching that watch once
it qualifies. When speech can proceed, describe a recovered condition
in the past tense and deliver the event once. Successful cancellation
or replacement discards the old pending event. Ignore late samples and
queued work belonging to retired requests or scopes.

### Shared observation cases

Use these independent synthetic sequences for Rust observation tests
and [Go evaluation tests](../../kiki-rio/internal/conditions/conditions_test.go).
Rust checks what survives merging and which
items lose continuity. Go applies those results and counts alert
utterances once output is available. Unless stated otherwise, use the
same verified scope, a 2,000 lb watch, a 300 second watch on A or a
new-warning watch on W. Each arrow denotes an applied update unless
the row specifies a merge.

| Input | Expected result |
| --- | --- |
| Register at 2,000 lb → 1,900 lb, or at A = 5 min → 4 min | One immediate alert in each run, zero repeats. |
| Fuel 2,100 → 1,900 → 2,100 lb during pilot speech | One later report of 1,900 lb. Merging before delivery so Rio sees only 2,100 lb yields zero. |
| W ON at registration → ON → OFF → ON | Zero through clear, then one. |
| W OFF → Delta omits W → ON | Keep OFF and announce once. Normal merging of OFF → ON → OFF to final OFF yields zero. |
| W OFF → disconnect → ON → OFF → ON | Rebaseline silently at recovery, then announce once on recurrence. |
| W OFF → invalid → ON, separately or merged with a continuity break → OFF → ON | Zero at recovery, then one. A continuous fuel update can still trigger while W is invalid. |
| Fuel 2,100 lb → disconnect or missing Delta base → fresh Snapshot at 1,900 lb | Suspend affected watches until resynchronized. One immediate fuel alert. A recovered W starts a fresh baseline. |
| Fuel invalid → valid 1,900 lb, separately or merged | Preserve the break and evaluate the restored state immediately. One alert. |
| A = 6 min → select B → omit A in a Delta → A ETA unknown → A = 4 min | Keep A throughout. One alert for A, zero for B. |
| A = 6 min → explicit removal in a valid Delta → A = 4 min | End the unmatched watch. Zero even if removal and reappearance arrive together. Process removal first. |
| A = 6 min → reconnect → complete same-scope Snapshot without A → A = 4 min | End the watch. Zero until registered again. If the recovery Snapshot contains A at 4 min instead, announce once. |
| A = 6 min → truncated list, unready empty source or Snapshot covering another scope → valid A = 4 min in the original scope | None proves deletion. Retain the watch and announce once on valid recovery. |
| A qualifies at 4 min while speech waits → remove A | Keep the earned alert and speak once. |
| Full queue → fuel 1,900 → 1,800 lb → same-scope reconnect → free capacity | Deliver 1,900 lb once. Replaying the update adds zero. |
| Same full queue case, but cancel, replace with 1,500 lb or end the operation before delivery → late 1,900 lb | Zero old alerts in all three runs. The replacement remains unmatched. |
| Restart Rio with one pending alert and another armed watch → same qualifying Snapshot | Zero retained watches, pending alerts or utterances. |

For an illustrative altitude crossing below 1,000 ft, applying 1,200 →
980 → 1,100 ft similarly gives one event. Applying only 1,200 → 1,100 ft
gives zero. No replay of unseen transitions or altitude tool is required.

## Mission timers

“Remind me in five real minutes” keeps the [current real timer rules](../ipc/rio-voice-v3.md#timer-requests).
“Give me five minutes of mission time” follows the
[mission timer decision](../adr/mission-timer-ownership.md) on the protected relay.
The following tables specify synthetic replays.

### Registration and expiry

For each accepted request Rio keeps the ID, verified owner, voice
operation, mission run and generation, reminder, deadline and processing
state. Set the deadline once to qualified mission elapsed seconds plus
the requested duration. Start date, UTC offset and calendar rollovers
do not enter the calculation.

Apply each valid measurement immediately, even if the rate is unknown.
Between measurements use the [shared virtual clock](world-model-observations.md#virtual-clock)
only while connected and within the DCS ±1 mission second error budget.
A missing time mapping or excessive uncertainty can prevent projection
while leaving the measured sample intact. Never subtract the tolerance
from the deadline.

At or beyond the deadline, move a waiting ID to pending speech once.
Confirmed cancellation retires the ID and removes any unsaid reminder.
For a waiting timer schedule one check after `(deadline_s - elapsed_s) / rate`
real seconds for a qualified positive rate. Pause at zero and wait for
new evidence at unknown rate. On a correction or rate change invalidate
the old check and evaluate again. On disconnect or clock invalidation
drop the check and suspend evaluation. At wake-up verify scope, waiting
state and the current reservation, then recompute against the latest
qualified clock. An early wake-up can only reschedule or wait.

Unless stated otherwise, register 300 seconds at 1200 for a deadline of
1500. Each row starts a separate run. Times prefixed with *t* are real
seconds on a virtual monotonic clock. Assume exact time mapping unless
the row introduces uncertainty. Every run makes zero periodic queries
and zero Core requests to confirm expiry.

| Ordered inputs | Expected result |
| --- | --- |
| Request before valid elapsed time → Snapshot at 1200 | Return `unavailable`. No ID or automatic registration on recovery. |
| Register without start date or UTC offset → cross local or UTC midnight → 1499 → 1500 | Same deadline throughout. Zero notices at 1499, one at 1500. |
| *t* = 0 at 1400, rate 2 → no Delta → *t* = 49.9 → 50 | Estimate 1499.8 then 1500. One scheduled check at 50 queues one notice. |
| *t* = 0 at 1400, rate 2 → pause at 10 at 1420 → resume at 40 at rate 4 → old check at 50 → 60 | Replace the 50 check with one at 60. Ignore the stale wake-up at 1460. Queue once after 20 seconds at rate 4. |
| 1498 at rate 4 → next measurement 1502 before callback → callback | Queue once on crossing. The callback adds zero. |
| 1490 at rate 1 → correction to 1503 → correction to 1490 → 1500 | Queue once at 1503. Neither correction nor recrossing rearms the ID. |
| *t* = 0 at 1490, rate 1 → correction at 5 to 1480 → old check at 10 → 25 | Ignore old check at 1485. Queue once at 25. |
| Confirm cancellation at 1499.9 → scheduled check → 1501 | Zero expiries and zero speech. |
| 1499 with unknown rate → wait → valid 1500 with unknown rate | No extrapolation. Queue once on the measurement. |
| 1499 at rate 2 with 100 ms mapping uncertainty and 1 s source tolerance → 1 real second passes → measure 1501 | Combined bound 1.2 s excludes the estimate. Queue only on the valid measurement. |

With ordinary 10 Hz sends and no input completion, let each change below occur just after a
send and arrive 100 ms later. Each row starts at the change instant.
Use the producer instant for the new anchor. The last column compares
the old projection with actual elapsed time just before application.

| Change → next Delta | Projection → corrected elapsed | Signed error (mission s) |
| --- | --- | --- |
| Pause at 1420 from rate 2 → rate 0 | 1420.2 → 1420 | +0.2 |
| Resume at 1420 from rate 0 → rate 4 | 1420 → 1420.4 | −0.4 |
| Change at 1460 from rate 4 → rate 2 | 1460.4 → 1460.2 | +0.2 |

All three corrections leave the timer waiting. Measure speech delay
separately. If expiry at *t* = 60 is exact and the first audible output
starts at 63, clock error is zero and delivery delay is three real seconds.

### Recovery and pending speech

Keep waiting timers and unsaid reminders during an observation gap in
the same operation. Verify owner, operation and mission generation before
resuming. A Core instance change alone leaves continuity unknown.
Evaluate immediately on the first valid elapsed value after a fresh
Snapshot. Never add wall time spent disconnected.

| Ordered inputs after registration | Expected result |
| --- | --- |
| Disconnect → same mission at 1400 | 100 mission seconds remain. |
| Disconnect → same mission at 1500 or 1530 → repeat Snapshot → reconnect again at 1530 | One expiry and one queued reminder in either run. No replay after delivery. |
| Disconnect → same mission paused at 1300 → wait | 200 seconds remain until progress resumes. |
| Invalidate clock → old wake-up → reconnect without elapsed time → valid 1530 | No action through the incomplete Snapshot. Queue once at 1530. |
| Core restarts → same name at 1530 → verified continuity and fresh 1530 | Hold while any identity is unknown. Queue once only after proof. Without proof remain suspended. |
| Change seat in the same verified mission → fresh 1500 | Keep timer and queue once. Reacquire seat observations and discard old seat watches and pending alerts. |
| Mission ends or changes → new run at 1530, even with the same name | Discard old mission timers and their queued reminders. Zero old speech. |
| IDs A and B due together → 1500 → duplicate update | Two expiries, one reminder per ID. |
| 1500 during pilot speech → disconnect → same scope at 1530 → output free | Keep one pending reminder. Speak once without registering again. |
| Same sequence with confirmed cancellation before output frees | Discard pending speech. Zero deliveries even after reconnect. |
| Start real and mission timers together → DCS disconnects for 300 real seconds with speech available → recover at 1400 | Real timer speaks at 300. Mission timer waits with 100 remaining. Pause or mission replacement also leaves the real timer running. |
| Disconnect with a state watch and a change watch → same scope with qualifying state and changed value | Fire the state watch once. Silently reset the change baseline per [condition alerts](#condition-alerts). |

### Operation lifetime

Keep all three kinds in operation memory only. For each cell below run
two independent interruptions, first ending the voice operation and
separately restarting Rio. Reconnect to the same mission, apply the
last column and free speech. In all twelve runs expect zero restored
registrations, pending messages or utterances. Never recover deadlines,
baselines or processing state from conversation history, Git Memory or
Core completions.

| Request | Interrupt while waiting | Interrupt with speech blocked | Input after reconnect |
| --- | --- | --- | --- |
| Real timer, 300 s | After 299 real seconds | Due at 300 | Advance another 300 real seconds |
| Mission timer | At 1499 | Due at 1500 | Snapshot at 1530 |
| Fuel alert at 2000 lb | At 2100 lb | Matched at 1900 lb | Snapshot at 1800 lb |

### Timer ownership checks

| Existing evidence | Regression check |
| --- | --- |
| [Core tests](../../crates/kiki-api/src/world_model/mission_timers.rs) advance 1200 → 1499 → 1503 and recover current-generation completions from a history capped at 128. | Replay the crossing in Rio with no Core completion history. Expect one expiry even if a legacy completion arrives later. |
| [Integration](../../crates/kiki-runtime/src/application/integration/records.rs) retains flight notes. The [native replay](../../kiki-rio/internal/voice/core_relay_notices_test.go) uses a scoped permit and a World Model Delta. | Expect one Rio ID, zero parallel Core starts and one spoken reminder, with no competing Integration notice. |
| [Core tool callers](../../crates/kiki-runtime/src/core_tools.rs), [stream consumers](../../crates/kiki-runtime/src/runtime/lua_task.rs) and [local observations](../../crates/kiki-runtime/src/application/integration/local_core_observation.rs) use Core IDs, elapsed events or completion snapshots. | Check that legacy IDs cannot also register in Rio. Check direct start and cancellation, event delivery and snapshot recovery independently before retiring any shared path. |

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

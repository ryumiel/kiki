# World Model observations

These Rust producer and Go consumer cases cover the
[verified exchange](../ipc/rio-voice-v3.md#world-model-exchange).
Live sources cover aircraft, seat, estimated power, weight on wheels,
channel rosters, altitude, elapsed seconds, fuel, destinations and warnings.
Verified rates and calendar evidence are replay inputs.
Compare the state after each input. Names and arrays below are logical
examples. The [consumer rules](../arch/rio-boundary.md#world-model-consumers)
apply separately.

## Register a definition

An Activity supplies a tree. A group has named children only. A leaf has
a type, unit (including unitless), description and single or targeted
cardinality, with no children. Reject mixed nodes, empty segments, duplicate
names and literal dots in segments before flattening. Thus a single
`flight.altitude` segment cannot shadow nested `flight` then `altitude`.
Reject duplicate full paths even if metadata agrees.

| Group | Leaf | Resulting ID | Type | Unit | Description |
| --- | --- | --- | --- | --- | --- |
| flight | altitude | flight.altitude | number | ft | Current altitude |
| route | altitude | route.altitude | number | ft | Planned altitude |

Register in either order and expect exactly the same two single fields.
Normalize once per definition revision and publication scope. Changing
1200 to 950 updates state only. Reject a new batch containing an undeclared
`speed` or string `"950"` for altitude as a whole, suspend the affected
scope and resynchronize. After replacing definition 1 with 2, ignore even
a higher state version under 1. Wait for the first Snapshot under 2.

## Establish identity

[Core's current mission reference](../../crates/kiki-runtime/src/core_tools.rs)
checks the active lifecycle and Core instance. Within that instance use
mission ID and generation as evidence of one run. The
[context projector](../../crates/kiki-runtime/src/application/integration/activity.rs)
also tracks player revisions. Catalog validation is separate. A changed
[generation](../ipc/core-rio.md#observed-mission-context) retires the old
binding even when a challenged reconnect restores the same mission ID.
Rio sees opaque scope transitions
and publication identity. These can retire data but cannot establish
cross-publication mission continuity by themselves. The extension needs
a verified run identity independent of seat and a separate binding for
each Activity, player, seat and model scope.

| Input from the same logical provider | Expected state |
| --- | --- |
| No negotiation, then agreement without a Snapshot | Existing operations continue once. Both stages have no model data. |
| Core C, run M generation 7, seat 0, Snapshot s1 | Use s1 only for its current publication. |
| Seat 1, same verified C/M/7 | Same mission, new scope. Stop using seat 0 and all s1 fields, including aircraft. Await replacement. |
| Reconnect to C/M/7 in the same seat | Same logical scope, fresh attachment. Reject old frames and await a new complete baseline. |
| New mission ID, same name, generation 8 | New mission. Drop dates, offsets, targets and clock anchors. |
| Core D restarts with matching labels and counters | Continuity unknown. Require fresh state. No inheritance without independent cross-instance proof. |

## Shared DCS baseline

Read this compact fixture as kind, publication, scope, definition version,
state version and rows. Each row gives field, optional target, value,
observation time in real milliseconds and source continuity token.
The definition supplies units and types. Null **value** means invalid.
Elapsed time carries a number and its rate. Assume all listed sources
are verified and each declared collection is complete.

```json
["S","p1","s1",1,10,[
  ["aircraft",null,"Type1",0,"player1"],
  ["seat",null,0,0,"player1"],
  ["power",null,true,0,"panel1"],
  ["wow",null,false,0,"panel1"],
  ["flight.altitude",null,1200,0,"lua1"],
  ["fuel",null,5000,0,"lua1"],
  ["selected",null,"A",0,"nav1"],
  ["destination.name","A","Port",0,"nav1"],
  ["destination.name","B","Port",0,"nav1"],
  ["destination.eta","A",4,0,"nav1"],
  ["destination.eta","B",8,0,"nav1"],
  ["warning","W",false,0,"panel1"],
  ["mission.elapsed_s",null,[3600,2],0,"clock1"],
  ["mission.local.date",null,"2025-01-01",0,"clock1"],
  ["mission.local.time",null,"00:30:00",0,"clock1"],
  ["mission.utc.date",null,"2024-12-31",0,"clock1"],
  ["mission.utc.time",null,"21:30:00",0,"clock1"],
  ["radio.recipients","1",[["A","tower"],["B","crew"]],0,"com1"],
  ["radio.recipients","2",[["D","tower"]],0,"com1"]
]]
```

| Item | Unit and evidence required for current use |
| --- | --- |
| Aircraft | Type label from current associated player observations. Clear on replacement. |
| Seat | Unitless index from [ownship Export](../../scripts/dcs/KikiExport.lua). The diagnostic trace alone cannot bind a player. Unknown, denied or switching clears the old index. |
| Power | [Core estimate](../../crates/kiki-core/src/context_v2.rs) Running maps to true, Unpowered to false, Unknown to unavailable. |
| Weight on wheels | Qualified Core boolean. Keep false distinct from missing. Never substitute flight phase. |
| Altitude | Finite [ownship Lua altitude](../../crates/kiki-api/src/world_model/note_observations.rs) in feet, including zero. |
| Fuel | Current [Core total](../../crates/kiki-api/src/world_model/mod.rs) in lb from both internal and external samples. Reject missing components and invalid totals. |
| Destination | Current selection ID and stable IDs with labels and optional ETA in minutes. Require current navigation sources and calculation inputs for ETA. |
| Warning | Boolean per declared warning ID from current player and fresh panel evidence. Missing or ambiguous input cannot establish OFF. |
| Mission time | Verified mission seconds, local and UTC calendar dates and times to seconds, qualified separately below. |
| Radio | Complete list of callsign and category pairs per [Core channel](../../crates/kiki-api/src/world_model/types.rs) mapped to a transmit route. Require confirmed channel and roster coverage. |

[Navigation](../../crates/kiki-api/src/world_model/navigation.rs) can skip
unavailable source families before counting omissions and has a byte
budget. Even zero omissions cannot prove coverage. The current alert
projection takes at most 128 recognized warning entries. Require a complete
declared set for each navigation family, warning set and channel roster.
For limited coverage, declare a separate complete subset with its own
scope. Reject truncated replacements and stop using uncertain data without
inferring deletion.

## Replay state changes

Start each case from the baseline unless specified. Singles use the field
ID alone. Targeted values use the pair of full field ID and stable target
ID within their collection and scope.

- Reverse the two Port rows and select B. A still has 4 minutes and B has
  8. Update only B to 6. A retains its original time and proof. Invalidate
  A's ETA explicitly and retain its name. Adding C needs no new definition.
- Delete A explicitly or install a newer complete same-scope Snapshot with
  only B and selection B. Remove all of A in either case. A different
  scope's B-only Snapshot leaves A intact. After reconnect with an unready
  source, membership is unknown. Neither report A as deleted nor use 4.
- Replace channel 1 with B and C, then an empty list, then invalidate it,
  then delete it. Expect two candidates, confirmed zero, unknown roster,
  then no channel. Channel 2 retains D throughout. Reconnect clears both
  until confirmed anew. Naming D on a turn never edits either roster.
- Core observes 1200 ft again under continuous validity. Refresh source
  health locally and send nothing. Rio retains time 0. Reusing a cached
  sample cannot refresh health. On Lua expiry invalidate dependent fields,
  leaving independent panel data usable. Recovery at 1200 needs a newly
  observed row and proof. Zero feet is also a valid recovery.
- [Local observation caching](../../crates/kiki-runtime/src/application/integration/local_core_observation.rs)
  can return an earlier alert alongside later validity. Capture value,
  unit reference, time and evidence together. If evidence changed during
  reuse, invalidate the affected value until resampled. A later token
  cannot certify the old value.
- From version 10, invalidate fuel at 11 and change B's ETA at 12.
  Applying 10→12 must give the same state as both steps. Ignore repeated
  12, delayed 11 and another publisher's 13. At 12, receiving 13→14
  blocks that scope. Ignore late patches until a new complete Snapshot
  at 15 restores use. Accept 15→16 next.
- Within one interval OFF → ON → OFF needs only final OFF, possibly
  unchanged. OFF → invalid → ON needs ON **and** a break for that warning.
  The Core source continuity counter advances on return from disconnection
  or staleness. It can signal source breaks but misses a single field lost
  on an otherwise live source. Preserve per-field breaks as well.
  For confirmed A deletion followed by A reappearance, carry removal
  before the new incarnation even if the ETA matches. Distinguish this
  from a value break. Never invent unobserved transitions.

## Measure publication

Require one finite positive Delta limit in Hz per model. Reject omission,
zero, negative, NaN and infinity. All fields share the interval of
1000 / Hz real milliseconds for ordinary sends regardless of pause or
acceleration. The [input completion exception](../ipc/rio-voice-v3.md#input-completion-and-scope)
applies on the publishing connection. This limit controls neither sampling
nor validity nor Snapshot timing.

For each changed batch insert the last published version before the result
version and use kind `D`. Measure UTF-8 bytes after compact JSON serialization
without a newline. Use the baseline above and the exact rows below.
The virtual clock starts with no prior Delta and no input completions.

| Real input (ms) | Result | Rows sent | Send at 10 Hz (ms) | Send at 5 Hz (ms) | Bytes |
| --- | --- | --- | --- | --- | ---: |
| 0 | Snapshot 10 | Baseline | 0 | 0 | 792 |
| 5 | Unchanged | None | — | — | 0 |
| 10 | 10→11 | `["flight.altitude",null,1210,10,"lua1"]` | 10 | 10 | 65 |
| 30, 70, 100 | 11→14 | `["fuel",null,null,30,"lua2"]`, `["destination.eta","B",6,100,"nav1"]` | 110 | 210 | 91 |
| 350 | 14→15 | `["fuel",null,5000,350,"lua3"]` | 350 | 410 | 55 |

Version 12 invalidates fuel. At 13 B moves to 7 minutes and at 14 to 6.
The last change wins per key without moving the deadline. Even if input
stops at 100, flush once. The first pending row waits 80 ms for shared
DCS and 180 ms for the example Activity. The last waits 10 and 110 ms.
At 350 ms DCS sends immediately. The 5 Hz model waits another 60 ms
until the next interval ends. Send nothing on idle ticks. Total payload is 1003 bytes at either rate,
excluding definitions, framing, transport and scheduling overhead.

Repeat at 10 Hz. At 100 ms, let Integration acquire the last change
in the batch and then process a valid input completion. Send 11→14 before completion, 10 ms earlier
than the ordinary tick. If socket submission succeeds at 105 ms, the next
ordinary Delta is eligible at 205 ms. A second completion at 120 ms with
no changes sends zero extra bytes and keeps that deadline. With a new
change at 115 ms, submit it before the second completion at 120 ms and
resume ordinary sends at 220 ms. Neither case adds a query round trip.

Repeat with a busy source lock at completion. If Integration already holds
11→14, submit the same changes before completion even across partial writes.
If only Core has applied the changes and Integration has acquired none,
send no Delta. Rio keeps version 11 for that input and uses version 14
for a later input once it arrives, subject to validity and scope.

In a separate run install a complete recovery Snapshot 15 at 105 ms
including the latest changes. Discard pending 11→14. No old flush occurs
at 110 or 210. The next Delta uses base 15 and still respects the interval
since the last Delta.

## Replay mission time

### Source checks

The [mission table](https://wiki.hoggitworld.com/view/Miz_mission_structure)
defines `date.Year`, `date.Month`, `date.Day`, `start_time` in seconds
since midnight and `theatre`. The existing
[VAICOM path](../../scripts/vaicom-lua/Append.Core.RadioCommandDialogsPanel.lua)
reads theatre and start time from `env.mission`. It does not establish
date availability. The [Lua environment guide](../knowledge/dcs-lua-api.md)
separates Hook, mission and Export access.

| Environment | Checks before qualifying a sample |
| --- | --- |
| Single player | Compare Hook `DCS.getCurrentMission().mission` date and start with a known mission and available `env.mission` fields. Match Export `LoGetMissionStartTime()` and `LoGetModelTime()` seconds to that run and displayed local time. |
| Multiplayer client | Repeat on the joined client after load and reconnect. Test each permitted Hook field and Export reading independently. Mission filename can be nil. Server-side access proves nothing about client fields. |
| Both | For the same theatre, check the [OpenKneeboard Hook candidate](https://github.com/OpenKneeboard/OpenKneeboard/blob/master/src/dcs-hook/OpenKneeboardDCSExt.lua#L171-L184) `Terrain.GetTerrainConfig('SummerTimeDelta')` against simultaneous local and UTC displays across maps and seasonal dates. Verify sign, units, zero and date dependence before converting. |

These are source inspections and qualification cases. No live simulator
result here establishes client date access, local basis, rate or offset.
Leave unverified inputs unavailable. Never substitute PC time or zone.
Check pause and resume callbacks against `DCS.getPause()` and measure
model seconds per real second against a verified speed source. A stalled
feed alone proves neither pause nor rate.

### Calendar cases

Core binds elapsed seconds and calendar evidence to the same sample.
For a confirmed local start, add elapsed to start seconds before splitting
into whole days and seconds within the day. For UTC subtract the verified
local-minus-UTC offset before splitting, using floor division even for
negative totals. Apply the day carry to the Gregorian start date. Keep
each date and time consistent when applying partial changes. An unchanged
date can be omitted from a Delta. Explicitly invalidate lost evidence.

| Local start and offset | Elapsed (s) | Juliet date and time | Zulu date and time |
| --- | ---: | --- | --- |
| 2024-12-31 23:30 +03:00 | 3600 | 2025-01-01 00:30 | 2024-12-31 21:30 |
| 2024-02-28 23:30 verified +00:00 | 3600 | 2024-02-29 00:30 | 2024-02-29 00:30 |
| 2024-02-28 23:30 +00:00 | 176400 | 2024-03-02 00:30 | 2024-03-02 00:30 |
| 2024-12-31 23:30 unknown offset | 3600 | 2025-01-01 00:30 | Unknown |
| Unknown date, 23:30 independently verified +03:00 | 3600 | Unknown date, 00:30 | Unknown date, 21:30 |
| Replacement mission, elapsed only | 0 | Unknown | Unknown |

All displayed seconds are zero. Return only supported components on a
partial read. Restore missing components only on fresh evidence. A timer
can use qualified elapsed seconds without a calendar.

### Virtual clock

Default `none` returns the last qualified observation. Only numeric
fields may opt into `linear` with an absolute tolerance in field units.
For elapsed time use one second. Evaluate from the original anchor as
`value + rate × real seconds since observation`. Keep the estimate separate.
It never updates proof, sample time or the next anchor.

| Real seconds | Input or query | none (s) | linear (s) |
| --- | --- | ---: | ---: |
| 0 | Snapshot 3600 at rate 2 | 3600 | 3600 |
| 3 just before pause delivery | Query | 3600 | 3606 |
| 3 | Pause anchor 3606 at rate 0 | 3606 | 3606 |
| 8 | Resume anchor 3606 at rate 0.5 | 3606 | 3606 |
| 12 | Query | 3606 | 3608 |
| 13 | Clock source invalidated | Unknown | Unknown |
| 14 | Disconnect | Unknown | Unknown |
| 15 | Same run reconnected, query before Snapshot | Unknown | Unknown |
| 16 | Fresh Snapshot 3612 at rate 1 | 3612 | 3612 |
| 18 | Query | 3612 | 3614 |

For this run assume no intervening correction. A pending timer due at
3611 cannot be evaluated during the gap. At 16 the first valid sample
shows it is overdue. At 18 the old rate of 0.5 would incorrectly yield
3613 from the new anchor. Neither query changes the observation time of 16.

A threshold of 3608 becomes due at 12 under linear evaluation. If the
pause arrives at 3.1, the old estimate reaches 3606.2 before correction.
A threshold inside that interval could fire early. If pause and resume
are coalesced, use the resume value and rate together and exclude the
paused duration. For example, pause at 3 and resume at 3.05 at 0.5
with value 3606. At 3.15 expect 3606.05.

Compare Core measurements against the last published anchor at the same
instant. At 12 a reading of 3609 alone requires no correction. An
alternative reading of 3609.1 requires a new anchor. Always signal rate
changes, pause, resume and invalidation even within tolerance. Unknown
rate stops estimation. Source loss stops use. On reconnect wait for a
fresh Snapshot and recheck timer expiry from its first valid sample.
The transport owns no expiry event.

Map the producer observation instant to Rio monotonic time with measured
uncertainty. Never equate process origins or anchor at receipt. Include
queue, transit and mapping error when testing the budget. At rate 2 a
600 ms unaccounted delay costs 1.2 simulated seconds. Withhold a local
estimate outside tolerance and use an authorized Core read where available.
Do not advance a timer on an unqualified estimate.

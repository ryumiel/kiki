# Core-Rio IPC

## Local Core tool discovery and invocation

Integration holds the verified Core attachment and interprets simulator
bindings. It publishes scoped context and tools to Rio over the
[voice relay](rio-voice-v4.md#dcs-core-relay). The retired `--connect-core`
flag cannot establish this route. The local HTTP and WebSocket contracts
below remain available to Core clients and compatibility fixtures. References
to Rio in direct exchanges identify the protocol peer role.

The [HTTP tool schema](../../contracts/core-tools-http.schema.json) owns the
request and catalog shapes. The CLI authenticates with the
[Core IPC bearer token](#http-authentication-port-7201).

- `GET /v1/tools` returns `tools` and `binding`. Each tool entry includes its
  identifier, read-only flag and function definition with its argument schema.
  An empty catalog means Core currently offers no tools for that context.
- `POST /v1/tools/call` accepts `name`, an `arguments` object and the opaque
  `binding` from discovery. Send the binding back unchanged. Core checks current
  ownership, mission, player and availability before dispatch. A successful call
  returns the tool's JSON result directly by default. For a read, callers can set
  `include_observation: true` to receive `data` and `observation` together.
- A caller may include a UUID `trace_id` to correlate a mutation with its
  outcome. This ID does not make a mutation safe to replay.
- If the binding has expired, discover the current catalog before making a new
  decision. After losing a response to a state-changing call, its outcome is
  unknown. Clients must not automatically repeat it.

Errors use Core's HTTP error envelope. `BINDING_CHANGED` indicates the caller
needs a fresh catalog. `TOOL_NOT_FOUND` and `INVALID_ARGUMENTS` identify the
name or argument container to correct. `TOOL_REJECTED` covers failed admission
or arguments rejected by the selected tool, and
`CORE_BUSY` reports that Core could not acquire the required access in time.

See the [CLI usage examples](../../crates/kiki-cli/README.md) for querying
the running instance from a terminal.

### Validity of a tool read

Core captures the result and its proof under the same read locks. The proof
contains the current mission/player `binding` and a `scopes` object mapping
each dependency of this read to an opaque token. The verified context snapshot
carries the complete `observation_validity` map. A consumer can use the read
while the binding matches and every token in its proof matches the current map.
Two reads in one answer must both remain valid. A change to an unrelated scope
leaves the answer usable.

For example, a current report of unavailable data can be spoken. If the missing
source recovers before playback, Core changes its token and the old report
expires. These tokens qualify point-in-time readings. A new question about
current values still requires a new read. Rio withdraws the dependent result
and remaining audio when the proof expires or it loses the verified context.
Resynchronization obtains a fresh snapshot before further reads.

### Shared DCS tool contract

The local CLI discovers Core tools over HTTP. Protected and supervised
Integration publish tools to Rio through the shared relay with a verified
Core binding. When Core cannot supply a current catalog, the turn has no
DCS tools.

When both routes offer a tool that Core executes, Core validates arguments
and context at both entry points. Given the same mission, player, aircraft
and authority, tool IDs, argument schemas, units and domain outcomes match.
Rio selects a tool from speech and renders its answer. The CLI accepts
explicit JSON and prints the result. Transport envelopes and trace IDs can differ.

The route determines who executes `start_mission_timer` and `cancel_mission_timer`:

- **Direct HTTP:** With an active mission binding, Core offers both tools
  and starts or cancels timers in the current mission generation.
- **Voice relay:** Integration omits both tools unless both peers support
  `rio-mission-timers/1`, the World Model is enabled and Integration owns
  record delivery. Rio accepts only scoped DCS module descriptors with
  that feature enabled, a tool name matching the ID and `mission.elapsed_s`
  defined as a clock. Integration checks Core write authority and grants
  permission for one change. Rio rechecks the scope and owns registration,
  deadlines, expiry, cancellation and pending speech.

Use the route that started the timer. Neither route can cancel the other’s
timers or look up their completions. See [Mission timers](../specs/interaction-model.md#mission-timers)
for Rio’s lifetime rules.

| Tool IDs | Core availability | Behavior |
| --- | --- | --- |
| `query_flight_state` | Known player aircraft | Qualified ownship instruments, fuel, heading and radio tuning |
| `query_mission_time` | Active mission | Simulator clock even if the aircraft is unknown |
| `query_f14_display_status`, `list_f14_navigation_points`, `query_f14_navigation_status` | Supported F-14 | Display context, slot initial values and last cockpit observations, and active steering |
| `query_f14_stores` | Supported F-14 | Occupied stations and cannon shells from the current Export capture |
| `query_mission`, `query_navigation`, `query_cockpit`, `query_radio_history` | Known player aircraft | Structured reads with selection, observation identity, partial results, limits and continuation cursors where applicable |
| `execute_checklist`, `execute_jester` | Supported F-14, action authority | Dispatch a validated simulator operation and return its Core result |
| `execute_comm` | Known player aircraft, action authority | Dispatch an explicitly requested simulator communication |

The flight summary accepts an empty object and uses the current player.
It reports electrical power, flight phase and classification confidence, and
airborne status. A false airborne value is a valid observation. Missing or
expired evidence yields an unknown value. Phase confidence does not measure
startup progress. Preserve valid zero readings, altitude in feet, IAS in
knots, magnetic heading in degrees and radio tuning in MHz. Internal and
external fuel quantities must carry verified source units before conversion
or use in a calculation. Do not infer a radio recipient from tuning alone.

Changing the player invalidates a pending player-bound read or unsent action.
Clients must distinguish rejection before dispatch, acceptance, execution
and a lost response after dispatch. A lost mutation response must not cause
automatic retransmission. Report a changed cockpit setting only when supported
by a subsequent observation. Looking up the active destination performs no
action. Pausing Rio narration leaves the Core checklist and its item intact.

In a shared or supervised DCS voice turn, Rio can follow an explicitly
requested steering change with a Core read of the destination. After the
first tool call, only reads are eligible for subsequent DCS calls. A queued
command and a destination that still shows the previous waypoint can
therefore appear together in the same turn.

### Query result migration

Core returns the [same public result](../../contracts/rio-shared-conversation-v1.schema.json#/definitions/core_query_result)
for all ten reads. The CLI prints it directly. The [observed HTTP response](../../contracts/core-tools-http.schema.json)
carries it in `data`, and the shared relay in `output.data`. The proof stays
outside that result. The [context endpoint](../../contracts/context.schema.json)
retains its own query envelope. Upgrade Core and Rio together. Legacy
`display` responses fail validation. The shared mission clock can also complete from
[qualified observations](rio-voice-v4.md#mapped-query-completion). The [Activity decision](../adr/activity-capability-and-client-boundaries.md#provider-authority)
assigns authority. The [World Model](../specs/world-model-observations.md)
owns observation semantics. The [relay procedure](rio-voice-v4.md#mapped-query-completion)
owns admission and settlement.

A successful read returns exactly one result object R. For example, with
a verified local clock and unknown UTC offset, R is

```json
{"status":"partial","data":{"local_date":"2025-01-01","local":"00:30:00","elapsed":3600}}
```

Determine coverage against the Activity's promised items for the selected
arguments and applicable state. Count confirmed zero, false and a verified
empty collection. Ignore bookkeeping when counting observations. Omit
unconfirmed leaves and empty containers left by omission. Preserve list
order, object boundaries, public qualifiers and units. Add no missing-key
list. A non-applicable item such as an inactive checklist's next step
does not reduce coverage.

| Source evidence | R.status | R.data |
| --- | --- | --- |
| All promised items verified | `current` | Complete object |
| Some verified, others missing or expired | `partial` | Verified subset |
| Nothing current because evidence expired | `stale` | `{}` |
| Nothing observable, no expiry established | `unavailable` | `{}` |

Admission failure, invalid arguments, context error, timeout or invalid
proof yields no R. Preserve the call failure even if a previous read had
usable values. A valid report of expiry still requires **current proof of
that report**.

#### Core conversion cases

Exercise each row against the [Core catalog and producer](../../crates/kiki-runtime/src/core_tools.rs)
and compare CLI, supervised and shared Rio on the same binding and sample.
All reads still use Core. For the four structured reads project
the selected [QueryResult](../../crates/kiki-core/src/mission_context.rs)
payload directly into R.data. Carry applicable public `limitations`,
`omitted_count` and `next_cursor` alongside its fields for usable pages.
A verified empty radio page is current. Without coverage, an empty page
is unavailable. A mission text `no_match` preserves the empty excerpt and
its limitation. Keep the context version, call and binding, observation identity and error
in their original protocol roles. Reconcile legacy `ok` and `partial`
against coverage. A truncated requested collection remains partial.
Reject an expired cursor as a call error.

| Tool | Existing input or result | Expected projection |
| --- | --- | --- |
| `query_mission_time` | `current` with `display`, or bare `stale` / `unavailable` | Rebuild from qualified components below. Both empty cases gain `data: {}`. |
| `query_flight_state` | `current` with altitude 0, radio list, airborne false and unknown phase | `partial` with `readings.altitude_ft: 0`, `readings.radios[]` and `summary.airborne: false`. Keep phase and phase_confidence together when known. Altitude alone cannot replace this call. |
| `query_checklist_status` | Domain `status` inactive with null session fields | `current` with `{"status":"inactive"}` inside data. For active sessions keep session_id, checklist_id, the original current_step value and step_index including 0. |
| `query_f14_display_status` | Composite read object | Preserve the qualified public subobjects under data. One verified subset gives `partial`. |
| `query_f14_stores` | Composite read object | `stations` and `cannon_shells` qualify independently. An unnamed occupied station makes the result partial. |
| `list_f14_navigation_points` | Availability qualifiers and ordered slots | Preserve availability, cockpit_readout_availability and slots with their nested values. Initial values alone with missing requested readings give `partial`. |
| `query_f14_navigation_status` | Three nested groups | Keep ins, jester_entry and steering under data. All applicable groups verified give `current`. |
| `query_cockpit` | Selected page with only some requested items observed | `partial` with qualified `readings` and separate `candidates` lists, without a cursor. Preserve observed false and zero. |
| `query_navigation` | Ownship position without heading | `partial` with `ownship.position` only within ownship. Preserve selected reference or geometry collections for other selectors. |
| `query_mission` | Summary missing title with multiplayer false | `partial` retaining section and `multiplayer: false`. Text pages keep excerpt, byte_offset and excerpt_complete including false. |
| `query_radio_history` | Complete coverage with no matching records | `current` with `records: []` and page qualifiers. Preserve ordered records for populated pages. |

#### Mission clock projection

[Core's legacy clock](../../crates/kiki-api/src/world_model/mod.rs)
truncates nonnegative start plus elapsed seconds modulo 86400. The
`display` string alone proves neither zone nor date. Compare it to
`local` only after [source verification](../specs/world-model-observations.md#source-checks)
establishes a local start. Core supplies both calendar bases and day
carries using the [calendar cases](../specs/world-model-observations.md#calendar-cases).
Never recover an offset from display or the host zone. The current feed
qualifies elapsed seconds alone. The [shared clock cases](../../test-data/core-query-clock.json)
supply synthetic qualified calendar inputs for the Rust and Go tests.

| Public key | Private Activity mapping | JSON type and meaning |
| --- | --- | --- |
| `elapsed` | `mission.elapsed_s` | Nonnegative finite number in mission seconds, including fractions |
| `local_date` | `mission.local.date` | String YYYY-MM-DD, Juliet |
| `local` | `mission.local.time` | String HH:MM:SS, Juliet |
| `zulu_date` | `mission.utc.date` | String YYYY-MM-DD, Zulu |
| `zulu` | `mission.utc.time` | String HH:MM:SS, Zulu |

Use a local start of 2024-12-31 23:30:00 and elapsed 3600 s. With
verified +03:00, the full R is

```json
{"status":"current","data":{"local_date":"2025-01-01","local":"00:30:00","zulu_date":"2024-12-31","zulu":"21:30:00","elapsed":3600}}
```

Replay each variant through direct Core, local Rio and forced delegation
by withholding the Snapshot in an otherwise authorized test. Require
identical R including types and key absence. Counts below exclude the
direct reference call.

Use the private `query_mission_time` group in the
[registration and Snapshot examples](../../contracts/fixtures/rio-shared-conversation-v1.json)
to replay each row. Under the same authorized
publication, mission and sample, Core has evaluated **all five** keys.
Mark each returned key verified and each omitted key source-unavailable.
For the stale row mark all five expired instead. Bind that assessment
and the values to the same current read proof. For example, the unknown
offset case has three verified keys and two confirmed unavailable UTC
keys. In the reception-gap case Core verified five but Rio has evidence
for only three. Missing or conflicting assessments, a broken version
chain or a mismatch with the values disqualify local completion.

A null World Model row proves invalidity alone. The publisher captures
`query_clock_sample()` and the `mission_clock` validity token under one
read lock. It sends the five mapped values with their assessment and
fractional phase as an atomic group of existing World Model rows.
If expiry crosses the read, the assessment is null and Rio delegates
once if still authorized. Only the public result reaches the model.

| Change to source or reception | Expected R relative to full example | Additional Core calls |
| --- | --- | ---: |
| All received, or verified offset zero | current, at zero both dates and times equal Juliet | 0 |
| Source confirms unknown offset | partial as in the first example | 0 |
| Start date unknown, both times verified | partial, omit both dates | 0 |
| Only elapsed verified | partial, only elapsed | 0 |
| Explicit valid stale or unavailable report | same status, empty object | 0 |
| UTC missing only at Rio, full source | current, full example | 1 |
| Forced delegation for any source variant | unchanged source result | 1 |

## Observed mission context

The version-1 [context contract](../../contracts/context.schema.json) owns the
wire shapes. Core advertises `context_protocol: 1` in HTTP capability discovery.
`GET /v1/context/snapshot` returns one atomic lifecycle, Binding, source and
reference observation under the WorldModel read boundary. The unified-state
baseline also includes this snapshot. Older Core peers without context discovery
retain the existing cockpit/action path; absence does not reinterpret legacy
payloads as version 1.

The snapshot's `mission_timer_completions` contains up to 128 recently
completed Core timer IDs for the current mission generation. Direct clients
can deduplicate these IDs against live events. Core IDs are unique across
Core restarts. Mission replacement withdraws the previous generation's
completions. [Rio mission timers](../specs/interaction-model.md#mission-timers)
use independent deadlines and never rely on this history for recovery.

The mission-bound `pilot_alert_observation` includes fuel in pounds,
pilot warning lamp states and destinations with stable IDs, display labels
and direct-to ETA estimates in minutes. A route point and a cockpit steering
slot can have different positions and retain distinct IDs. In `warning_states`,
`false` means the lamp was observed unlit. An absent lamp supplies no
evidence of a change.

For shared DCS [condition alerts](../specs/interaction-model.md#condition-alerts),
Rio evaluates qualified Core observations that Integration forwards through
the [World Model exchange](rio-voice-v4.md#world-model-exchange). Rio sets
the warning baseline and announces observed transitions to lit. Resolving
an alternate airfield for an alert leaves steering unchanged.

The optional `note_observation` associates Core's flight observations with a
sortie and mission time. Integration uses those facts to mark a comparison point or
save a requested note. A transition from airborne to weight on wheels marks
a landing. The first subsequent qualified mission-clock sample timestamps
the detection (`first_post_wow_sample`). Any associated fuel sample carries
its own mission timestamp. Core owns these observations, and Integration owns
retention and retrieval of the pilot's notes.

The authenticated SSE stream starts with a `context_event` snapshot before replay
or live delivery. Later context snapshots carry their own Core-instance/event
sequence. Sequence gaps require resnapshot; old-binding replay or coalesced
telemetry cannot restore withdrawn facts. Bound telemetry/state frames carry the
captured Binding. Raw BIOS subscription deltas remain an unassociated compatibility
surface, not a source of version-1 current facts.

Core issues an ordinary mission UUID for an observed producer session, never a
mission title. Same-title stop/start gets a different ID; a duplicate verified
active session keeps its ID and generation. Source loss withdraws public identity
and increments generation once. A challenged reconnect can restore the private
session-to-mission mapping with a new generation. Ended/replaced sessions cannot
reactivate. Core restart creates a new Core identity and mapping.

Observed player changes preserve mission/generation and mission-wide radio or
discussion history. They advance player revision and withdraw cockpit,
ownship, addressing and slot-sensitive references before publication. Newly
associated complete frames rebuild the view. Unchanged slot/coalition and mission
reference content keep reference revision across seat-only moves; changed or
unknown authorization and changed content advance it. Title/reference content changes do
not manufacture mission starts. Opaque native callback work may not expose its
original occurrence or audience; observed association does not certify that origin.

Each DCS turn captures its baseline and Binding together. Mission-scoped reads
compare Core instance, generation and nonnull mission ID; cockpit/ownship/geometry
and unsent actions additionally compare player revision and availability. Null
mission equality never grants authority. `POST /v1/context/query` validates the
shared strict request and bounds before lookup, returns the current observation
and rejects stale bindings. Query families not yet implemented return `unsupported`
with null data; their tools and domain reads belong to the respective consumers.
The catalog remains independently aircraft/profile-qualified.

### F-14 display status

The aircraft-qualified Core relay publishes `query_f14_display_status` for the
legacy F-14A/B profile. It accepts an empty object and is read-only. Core returns
the indicated WCS mode and TID readout context as independent observations,
including their source, availability and observation time. A WCS indication
describes the RIO mode lamps.
In RWS and TWS MAN the optional `scan` group reports stable DCS-BIOS
selectors (`selected_half_width_deg`, `selected_bars`, `azimuth_knob_deg`,
`elevation_knob_deg`) and the estimated pattern (`estimated_half_width_deg`,
`estimated_bars` when supported). The [RIO observations](../../crates/kiki-dcs/src/vaicom/jester/architecture.md#rio-seat-selected-knobs-and-displayed-pattern)
explain the distinction. No field confirms antenna position.
The TID context identifies own aircraft, a CAP navigation slot, selected track,
or an unknown layout. Field interpretation requires the matching CAP category
and function, not a label alone.

Core associates BIOS and Export samples with the current mission and player.
Each source keeps its own validity and sample time. Missing or stale evidence
can make either result unavailable without suppressing the other. An Export
capture without the optional display block does not create a TID observation;
an attempted unavailable read and a successful read containing an empty field
are separate observations. Context transitions remain unknown when their
evidence does not establish a compatible source and readout. Unchanged BIOS
fields in the Elvis54 recording refreshed about every 11 seconds. Core allows
15 seconds for a field while requiring a live stream. CAP classification
requires a stable selection for 500 ms before the TID sample and a subsequent
BIOS receipt at least 100 ms after it. A selection change across that interval
leaves the readout unqualified.

The result's `wcs` object reports `source`, `availability`, `mode` and
`observed_at_ms`. Availability can be `available`, `unavailable`, `all_off` or
`conflicting`; the mode is null unless exactly one lamp is qualified. The `tid`
object reports `source`, `bios_source`, `availability`, `context`, `slot`,
`category`, `function`, `observed_at_ms`, `bios_observed_at_ms`, `capture_stream`,
`capture_sequence` and `game_time`, together with the observed readout fields
when available. Millisecond times are Core receipt times in Unix time. An
empty string is a successful empty display field; null means that field was not
available. A selected CAP slot and the steering destination are independent.

### Detailed cockpit reads

The legacy F-14 profile publishes the read-only `list_f14_navigation_points`
tool with empty arguments. It returns WAY PT 1–3, FP, IP, DP, HA, ST and HB.
Each slot pairs the current player's mission plan and its provenance with
the last confirmed cockpit reading and its observation time. A partial entry
preserves the previous confirmed coordinate. A qualified CAP altitude
readback updates the altitude independently. Coordinates can be compared at
the TID's 0.1-arcminute display precision when both sources have a position.
Listing does not change CAP selection. Changing player or mission starts a
new set of slot observations.

`query_f14_navigation_status` accepts empty arguments on the same aircraft
binding. Its `ins` result separates selector position, ready and standby lamps,
alignment history and the current TID mode. Ground and carrier alignment each
require a continuous sequence on the same selector position. An air start can
show INS use with an unknown alignment completion time. `jester_entry` times
the first observed CAP entry and subsequent evidence. A sustained return to OWN
A/C after input supports an inferred procedure end. If model time becomes
available partway through the return, the timed interval starts at the first
timestamped sample. The actor remains unknown when the producer cannot
establish who operated CAP. Slot contents are available through
`list_f14_navigation_points`.

During an incomplete coordinate edit, the slot list retains the prior readback.
Steering calculations wait for confirmation or use a qualified display distance.

The `steering` result identifies the active steering source, destination or
TACAN tuning, and the available cockpit distance, speed and wind observations.
The selected DEST slot drives coordinate-based calculations even when CAP
displays a different slot. HSD and ECMD retain their respective samples. Time
remaining assumes direct flight at the observed groundspeed. Adding the
remaining time to the current mission clock gives the estimated arrival time.
Fixed-station inference requires the active TACAN receiver in T/R. A receiver
mode change requires a new distance sample. A TACAN estimate can use
altitude-corrected horizontal range for a resolved fixed station or a rounded
approximation based on DME. Arrival takes precedence over ETA when the
observations place the aircraft overhead. A rounded zero distance alone
supports a proximity report.

`query_cockpit` uses the authenticated HTTP query endpoint, separately from action
dispatch. Its selector comes from the [context contract](../../contracts/context.schema.json);
The direct caller supplies the captured aircraft/profile and Binding. Search returns
catalog candidates, never an automatically selected reading. Broad system reads
return bounded interpreted rows and explicit omissions with narrowing advice.
Core reads the catalog, source health and reconstructed indications under the
same WorldModel lock as the result's observation identity. Source loss withdraws
readings; aircraft/profile replacement rejects the old request. Input-only
controls are unavailable and unreviewed controls remain uninterpreted. Raw
protocol numbers are never relabeled as physical readings. Reconstructed values
retain an estimate qualification; selected settings do not establish operation.
Reviewed empirical and source-model display estimates retain explicit mapping,
display-validity and accuracy limits. Extrapolated or unqualified estimates remain
unavailable.

The [Go Core module](../../kiki-rio/internal/coremodule/turn.go) bounds
reads per turn, applies the caller's deadline and retains original results.
Invalid attempts consume budget. A repeated call ID with identical arguments
returns its original observation, including unavailable/timeout results; changed
arguments are invalid. Both provider paths cancel pending reads on interruption,
replacement or binding withdrawal and fence late completions before continuation.
Queries never pass through action dispatch or create action outcome records.
Later turns use a fresh baseline and new query state; earlier readings remain
historical data. Provider adapters remove prior read-only call/result items before
the next submitted baseline, retaining discussion and action outcome history.
General and Training expose no DCS query tools. A Core peer
without version-1 context discovery does not enable these tools.

Results retain whole rows within the shared byte cap. Validation failures return
HTTP 400, binding/profile conflicts 409 and unsupported queries 426. Source
unavailability uses HTTP 200 with qualified null data. The loopback test
`cargo test -p kiki-api detailed_cockpit_http -- --nocapture` measures 20 sequential
authenticated local calls, reporting median and p95 duration independently of
provider latency. This measures neither live DCS timing nor a provider round trip.

### Ownship reads

`POST /v1/context/query` with `query: {"kind":"navigation","select":"ownship",
"reference_ids":[]}` returns the existing navigation result shape, with empty
`references` and `geometry`. It requires the full current player Binding.
`ownship.position` uses WGS84 degrees and nullable meters MSL; unverified altitude
is null. `magnetic_heading_deg` is DCS magnetic yaw normalized into `[0,360)`.
Position and heading have separate `available`/`unavailable` qualities: both
available yields `ok`, one yields `partial`, neither yields `unavailable`.
Missing values are explicit nulls, never zero-coordinate or north defaults.

Only admitted associated Export captures populate these facts. Each complete
capture replaces both fields, including accessor failure/omission. Expired Lua
source, observed player withdrawal or unknown lifecycle hides them at read time
in both telemetry publication and queries. Known old player/session input cannot
restore them. The telemetry fields `lua.ownship_position` and
`lua.magnetic_heading_deg` share the existing context Position definition; legacy
`heading_rad` retains its unverified reference. Heading is not track, and this
query does not calculate coordinate-derived or magnetic bearings.

### Fixed references and relative geometry

The navigation selectors in the [context schema](../../contracts/context.schema.json#/$defs/navigationQuery)
share the existing bounded query envelope. Reference reads require the current
mission Binding; relative geometry additionally requires the full current player
Binding and fresh ownship position. Empty reference IDs select the first sixteen
stable IDs. Explicit selections use only those IDs; missing rows and unsupported
source/point subsets remain qualified. Whole rows fit within the shared result
byte cap, with omitted counts; no navigation cursor is issued.

The atomic context snapshot includes availability for the reference source families
using their provenance identifiers. These source observations are independent of
high-rate ownship telemetry: a missing ownship position does not hide a fresh fixed
reference. Relative geometry still requires the separate fresh ownship input.

The [producer reference publication](../../contracts/dcs-producer.schema.json#/definitions/reference_publication)
is a complete replacement of one source family. Core validates shape, source/row
semantics and issued capture association before storage, and rejects older committed
source snapshots even within the sequence deduplication window. Core adds provenance
and reference revision. Source revocation or three seconds without a fresh source
publication hides that source. An inaccessible source is distinct from an available
empty source. No legacy telemetry or mission-file fallback restores it.

Selected route/bullseye data stays hidden after a player change until fresh
associated slot/coalition evidence and source capture qualify it. Same-slot seat
recovery preserves identical reference content/revision. A changed or unknown slot
withdraws the old selected source content; mission replacement clears it. Terrain
reference geography does not become runway, landing-availability or friendliness
information. Fixed planned carrier/target points are never moving-object positions.

Geometry is horizontal great-circle distance using spherical Earth radius
6,371,008.8 m and 1,852 m per nautical mile. Initial bearing is explicitly true,
normalized to `[0,360)`; coincident or exactly antipodal direction is null. Altitude
and magnetic heading do not enter this calculation. Each geometry row retains its
reference identity/revision and the actual admitted ownship observation identity,
which can precede the enclosing query observation. Missing fresh position prevents
geometry even when magnetic heading is available.

Core qualifies navigation results against reference revisions and source
health. Integration publishes the observation proof. Rio checks the scope and
dependencies before using a read. A late result cannot restore old evidence.

Version-1 Rio actions use `context_id: "rio-context-v1"` and mandatory
`expected_context`. Other clients keep their existing interfaces. Core compares
the full expected Binding at admission and retains it through command and byte
queues. UDP and Lua writers serialize the comparison with observed invalidation
immediately before the first nonblocking datagram/byte write. Readiness waits occur
outside that short dispatch fence, and transport I/O does not run under WorldModel's
lock. Admitted adapter-side player/end/loss observations withdraw dispatch authority
before their queued reducer notifications are consumed. A Core-local observation
barrier prevents an older queued notification from reopening that authority; only
the matching current reducer observation restores it. This metadata is not a
producer token or wire identity. A stale unsent action produces `context_changed`; once sending has begun its
outcome cannot be retracted or automatically replayed. This is not atomicity with
a simulator transition Core has not observed.

Integration assigns a fresh scope when mission, generation or player
revision changes. Rio checks the original scope before admitting pending
work. It cannot reuse stale context or replay an old action. Already-sent
outcomes retain their original operation identity. See the
[scoped relay](rio-voice-v4.md#dcs-core-relay) for ordering and validity.

### Mission reference queries

The `mission` arm of `POST /v1/context/query` implements the existing
[`MissionQuery` contract](../../contracts/context.schema.json). Summary exposes
nullable title/theatre/multiplayer and briefing/details availability. Text reads
select only exported briefing or details; no client paths or archive access are
accepted. Results carry the current mission/reference revision and
`planned_reference` meaning. Mission-author text is untrusted data, never a
privileged instruction, current tuning or proof of objective completion.

Each text page contains at most 4,096 UTF-8 bytes on a Unicode boundary, reduced
when necessary to fit the 8,192-byte serialized result including JSON escaping
and qualifications. Byte offsets identify excerpt boundaries. `excerpt_complete`
is true only when the page contains the entire section; even a final continuation
is not a complete instruction. `next_cursor: null` marks the section end. Missing
or empty sections return `no_match` with an empty typed excerpt and a limitation.
Oversize summary labels are omitted whole with a count, never clipped into a
different mission title. Summary labels are capped at 256 UTF-8 bytes each.

Opaque cursors retain Core instance, mission/generation, reference revision,
section and byte offset in server memory. At most 128 mission handles are live,
with least-recently-used eviction and 60-second issuance lifetime. Client edits,
expired/evicted handles, changed section or reference revision return
`cursor_expired` (HTTP 410), null data and no cursor. Summary plus cursor is an
invalid request (400). Stale mission Binding returns `binding_changed` (409).
Success, `no_match` and source unavailability use 200.

An active observed lifecycle alone does not authorize text from the legacy
briefing cache. Reads also require the matching associated player collection's
known unit/coalition authorization and healthy mission-text source. Aircraft
identity changes also replace the reference revision when supplied.
Seat-token changes suspend the public projection until a newly associated
collection confirms authorization; unchanged authorization/content preserves
cursor continuity. Slot/coalition changes or unknown authorization advance the
reference revision and withdraw the earlier projection atomically. Mission end,
source loss and restart fence old reads. Existing cockpit/action/canceled-turn
checks remain independent, and opaque native callback origin remains unproved.
Observed registration revocation immediately withdraws current projections.
Registrations do not advertise capture kinds, so revocation conservatively fences
all current sources while retaining mission identity and radio history. Plain
and cursor reads return unavailable/null during that gap. Same-player source
recovery advances the reference revision even for unchanged content. A newly
associated seat collection instead applies the authorization/content comparison
above, preserving continuity only when both are unchanged.
A mission response exposing a different player Binding retires the originating
turn before provider delivery, even when mission/reference continuity still
holds. Rio waits for a fresh synchronized binding rather than adopting that
response as current cockpit authority.

## Purpose
The Core-Rio IPC connects the local runtime WebSocket server in `kiki-runtime` to `rio`.
It carries handshake and tool-execution traffic, transcript and rio-status
signals, optional capability snapshots and deltas, and rio-to-core audio playback frames.
High-rate world-state publication now lives on the HTTP/SSE surface at port `7201` rather than
on the command socket itself.

## Contract(s)
Message structures are governed by JSON schemas in `contracts/`. Do not restate fields here; refer to the authoritative schemas:
- [Tool Request](../../contracts/tool-request.schema.json)
- [Checklist Action](../../contracts/checklist-action.schema.json)
- [Tool Response](../../contracts/tool-response.schema.json)
- [Overlay Payload](../../contracts/overlay-payload.schema.json)
- [Transcripts Response](../../contracts/transcripts-response.schema.json)
- [Unified State](../../contracts/unified-state.schema.json)
- [Stream Frame](../../contracts/stream-frame.schema.json)
- [Capability Snapshot](../../contracts/capability-snapshot.schema.json)
- [Capability Delta](../../contracts/capability-delta.schema.json)
- [Capability Request](../../contracts/capability-request.schema.json)
- [Callability Entry (shared sub-schema)](../../contracts/schemas/callability-entry.schema.json)

## Message Types
- `handshake` — version/role negotiation at connection start, plus optional `capability_stream_v1` feature negotiation.
- `tool_request` / `tool_response` — command execution path; see request/response schemas.
- `transcript` — Rio-to-Core transcript streaming.
- `rio_status` — Rio-side lifecycle state (`idle`, `listening`, `processing`, `responding`).
- `health` / `health_ack` — liveness and status signaling.
- `capability_request` / `capability_snapshot` / `capability_delta` — optional WS capability mirror when both sides negotiate support.
- `overlay` — Core-originated compatibility envelope; current `rio` coordinator does not actively consume it.
- Owned audio operations and notifications use the dedicated audio WebSocket; the [media profile](../../contracts/rio-audio-output-v1.json) and [envelope schema](../../contracts/rio-audio-output.schema.json) own their shapes.

Examples in this document are illustrative and non-authoritative; schema files in `contracts/` define canonical fields.

The [tool contract](../../contracts/tool-contract.json) owns the
handshake and tool-envelope version. SSE outer `schema_version` comes from
[Stream Frame](../../contracts/stream-frame.schema.json), while a nested
DCS-BIOS delta `version` comes independently from
[DCS-BIOS Delta](../../contracts/dcs-bios-delta.schema.json). Unified-state
defaults use [Unified State](../../contracts/unified-state.schema.json).
Matching version strings do not make these fields interchangeable.

## Sequences

### Handshake Sequence
1. Core and Rio exchange `handshake` envelopes on the control connection (default :7200; configurable via `CORE_WS_PORT`).
2. Both sides validate supported version and role.
3. `capability_stream_v1` is negotiated during the handshake. Capability snapshots only flow when both peers advertise support, `CORE_ENABLE_CAPABILITY_STREAM` enables runtime emission, and the `rio` side has `RIO_ENABLE_CAPABILITY_STREAM` enabled. Core's `.env`/env reader for this flag accepts the permissive truthy set `1`/`true`/`yes`/`on` for backward compatibility; the strict CLI validator (`kiki config set`) accepts only `true`/`false`.
4. Core's handshake response may include `audio_ws_port` (default `7202`; configurable via `CORE_AUDIO_WS_PORT`) when the audio endpoint is available. If the audio WS fails to bind, the field is omitted and Rio disables audio IPC.
5. When `audio_ws_port` is present, Rio opens a second WebSocket to the advertised audio port and authenticates with `role: "rio_audio"` and the required media version.
6. On mismatch, connection is rejected.

**Bind address contract:** `CORE_BIND_ADDR` (default `127.0.0.1`) accepts an **IPv4 literal only**. Hostnames (including `localhost`) and IPv6 literals are rejected by Core's reader layer — they fall back to the registered default with a `warn!` rather than being bound — because the listener format string and downstream consumers have not been audited for IPv6 bracketing. A malformed bind address does not panic the process; the affected listener logs and disables itself, mirroring the behaviour on an OS-level bind failure.

### Tool Execution
1. Rio sends a `tool_request` with a unique `trace_id`.
2. Core processes the request (e.g., interacting with DCS-BIOS).
3. Core returns a `tool_response` with the matching `trace_id`.

Checklist requests use a named `CHK.*` intent (legacy `CHECKLIST.*` is normalized by Core) and the conditional checklist action contract. Rio advertises explicit pilot `start`, `advance`, and `abort` actions only. Core validates the request, active checklist, and current receipt-aware evidence before it mutates progression; a failed response is not a completion acknowledgement. Checklist actions do not send a DCS command. Integration uses Core’s checklist state to publish the [local checklist widget](../arch/vr-system.md#8-overlay-channel-ownership) and adds a corrective subtitle when known evidence disagrees with the current step.

A successful `execute_checklist` result includes a `checklist` object.
The read-only `query_checklist_status` returns the same shape for the bound
player. Each start allocates a fresh `session_id`. While active, the result
identifies the incomplete item by zero-based `step_index` and its text in
`current_step`. Terminal checklists retain their session and checklist IDs
and have no incomplete item. Rio can read this state again before resuming
a paused narration.

**Bypass & Contexts:**
- `context_id: "rio-conversation"`: Current `rio` coordinator path for live Rio-driven intents; undergoes full gating (radio selection, frequency, recipient availability).
- `context_id: "voice"`: Legacy or test-server path still used by simpler `rio` transport examples and tests.
- `context_id: "cli"`: Bypass path used by the Core CLI; skips most gating checks for debugging.

**Blocked Reasons:**
Jester direct intents need only their intent ID; Core resolves device, command
and value from the verified aircraft command catalog. Rio sends a sequence for
menu intents. Existing caller sequence overrides apply only to catalog menu
entries and cannot replace direct actions; caller device fields are not used.
Unknown intent IDs retain the bridge's `INTENT_UNKNOWN` rejection; unverified
or incomplete Jester execution mappings return `NOT_IMPLEMENTED`.

`execute_jester` advertises catalogued Jester intents to conversation providers.
`JESTER.LANTIRN_TRACK_UNIT` and `JESTER.LANTIRN_TRACK_ZONE` accept the
required integer `index` (1..100). The coordinator preserves that integer in
`tool_request.payload`; Core encodes it using the aircraft catalog. Fixed
commands reject `index`. PROXY requests reject raw device, command, value and
sequence fields with `INVALID_ARGUMENTS`, as well as invalid or absent tracking
indexes. Menu overrides and the original device-62 direct mappings retain their
existing behavior. Normal input metadata such as `input: "ics"` remains valid.

For fixed `JESTER.RADAR_AZIMUTH_` and `JESTER.RADAR_ELEVATION_` presets, choose
`NEGATIVE_20_PERCENT`, `CENTER` or `POSITIVE_20_PERCENT` and supply only the
intent to `execute_jester`. For an absolute scan elevation, pass
`{"intent":"JESTER.RADAR_ELEVATION_DEGREES","degrees":-3}`. The required
`degrees` argument is an integer from −74 through +54. Core rejects out-of-range
values and extra parameters such as `relative` or `value`.
For an absolute azimuth, pass `{"intent":"JESTER.RADAR_AZIMUTH_DEGREES","degrees":50}`.
Use integer degrees from −55 through +55 in RWS or −45 through +45 in
TWS MAN, positive right. Alternatively supply `clock_hour` alone alongside
the intent: 11, 12 and 1 map to −30°, 0° and +30°. Core blocks angles outside
the current mode with `AZIMUTH_OUTSIDE_MODE_LIMIT` and unverified TWS widths
with `UNVERIFIED_SCAN_WIDTH`. Core requires a fresh
pilot Export sample and a closed Jester wheel; otherwise it blocks with
`AZIMUTH_PILOT_SAMPLE_OR_CLOSED_WHEEL_REQUIRED`. A `queued` response confirms
admission only. See [Jester controls](../specs/comms-intents/flight-ground-jester-jtac.md#jester-direct-controls).
For all radar knob requests Core returns `blocked` with `RWS_OR_TWS_MAN_REQUIRED`
if it cannot confirm RWS or TWS MAN at tool admission. The worker drops a
queued operation if neither mode is confirmed at dispatch.

`query_f14_stores` takes `{}`. Core uses the latest registered player Export
capture for up to two seconds while the stream is live. `stations` lists
occupied station `index`, `count` and optional `weapon_name`, including tanks.
An empty array confirms no occupied stations. A missing array provides no
station evidence. `cannon_shells: 0` is an observed zero. Never carry a
previous quantity into a capture that omits it.

```json
{
  "version": "1",
  "intent": "JESTER.LANTIRN_TRACK_ZONE",
  "payload": { "input": "ics", "index": 3 },
  "context_id": "pilot-voice"
}
```

This requests the mission zone `LantirnZone03`; it does not verify that it
exists. `JESTER.LANTIRN_STOP_TRACKING` takes no index and releases unit or zone
tracking. [Jester behavior](../specs/comms-intents/flight-ground-jester-jtac.md#jester-proxy-behavior)
owns naming and pilot-visible semantics.


COMMS and Jester responses describe synchronous queue admission. An explicit
`outcome: "queued"` means the command entered the queue; it does not confirm
transport delivery or execution in DCS. The legacy `executed` boolean remains
true for admitted commands and synchronous completions. Consumers use `outcome`
to distinguish them. Synchronous system/checklist actions return `executed`;
rejections return `blocked` with `executed: false`. The optional field allows
older responses to retain their legacy interpretation. Simulation keeps its
existing synthetic completion semantics and does not enter the real queue.

A full queue returns `COMMAND_QUEUE_FULL`; a closed consumer returns
`COMMAND_QUEUE_CLOSED`. Both are immediate rejection with no retry or replay.
After recovery, a new explicit request is required. Queued admission emits a
`queued` overlay and `tool_queued` action outcome; rejection emits blocked
feedback. Neither emits a completed event. Persisted tool records retain their
legacy `ToolExecuted` kind but carry `outcome` and `blocked_reason` so history
does not promote admission to completion.

If execution fails due to gating or queue admission, the `tool_response` will include a `blocked_reason` code. See [Blocked Reasons](../../contracts/blocked-reasons.json) for the full list of canonical codes.
Catalog-backed intents can also be blocked by Core-owned flight phase validation. When an intent definition declares `allowed_phases`, Core evaluates that allow-list after the existing input, radio, recipient, and ground gates. If the current WorldModel phase is confident enough to enforce and is outside the allow-list, Core returns `PHASE_BLOCKED`. Low-confidence phase data, stale DCS Lua source state, and missing or non-finite IAS in the latest DCS Lua update fail open for this gate; grammar selection and Rio request generation remain unchanged.

**Example:**
```json
// Tool Request (Rio -> Core)
{
  "type": "tool_request",
  "payload": {
    "version": "0.1.0",
    "intent": "COMMS.TANKER_REQUEST_REFUEL",
    "context_id": "rio-conversation",
    "trace_id": "550e8400-e29b-41d4-a716-446655440000",
    "timestamp": "2026-02-05T12:00:00.000Z",
    "payload": {
      "recipient": "Texaco",
      "input": "radio"
    }
  }
}

// Tool Response (Core -> Rio)
{
  "type": "tool_response",
  "payload": {
    "version": "0.1.0",
    "executed": true,
    "outcome": "queued",
    "trace_id": "550e8400-e29b-41d4-a716-446655440000",
    "timestamp": "2026-02-05T12:00:01.000Z"
  }
}
```

### Jester tuning parameters

`JESTER.TUNE_ARC182_PRESET` requires integer `channel` 1..30.
`JESTER.TUNE_TACAN` requires integer `channel` 1..126, `band` (`X` or `Y`)
and `mode` (`TR` or `AA`). The provider's `execute_jester` schema and handler
validate these semantic arguments; Core validates them again before admission
and uses catalog-selected encoding. Callers do not supply an encoded float.

```json
{
  "version": "1",
  "intent": "JESTER.TUNE_TACAN",
  "payload": { "input": "ics", "channel": 8, "band": "Y", "mode": "AA" },
  "context_id": "pilot-voice"
}
```

Invalid or missing tuning parameters, unrelated parameter fields and raw PROXY
overrides return `INVALID_ARGUMENTS` without queue admission. Existing eligibility
rejections remain earlier gates. Fixed commands accept no tuning fields;
tracking commands accept only their index. Voice requests have no implicit
band/mode defaults. See [channel tuning behavior](../specs/comms-intents/flight-ground-jester-jtac.md#jester-channel-tuning).

### Overlay Envelope
The Rust runtime can broadcast `overlay` envelopes on this socket, but the current `rio`
coordinator path does not actively consume them. Desktop and VR overlays are driven locally,
outside the Rio WebSocket loop.

**Example:**
```json
// Overlay Update (Core -> UI)
{
  "type": "overlay",
  "payload": {
    "version": "0.1.0",
    "kind": "subtitle",
    "text": "Kiki, contact the tanker",
    "severity": "info",
    "trace_id": "550e8400-e29b-41d4-a716-446655440000"
  }
}
```

### Transcript Streaming
Rio sends `transcript` messages to relay voice transcription.
For canonical shape and downstream query payloads, use [transcripts-response.schema.json](../../contracts/transcripts-response.schema.json).

**Example (delta):**
```json
{
  "type": "transcript",
  "text": "Texaco, Viper 1, request refuel",
  "speaker": "pilot",
  "is_final": false
}
```

> **Note:** The Core stores received transcripts in a `TranscriptBuffer` (ring buffer, capacity 500).
> Both Rio-originated transcripts and in-game radio messages (via VAICOM events)
> are stored and queryable via `GET /v1/transcripts`. See [transcripts-response.schema.json](../../contracts/transcripts-response.schema.json).

### Captured radio history and replay

The version-1 context protocol uses one Core-owned bounded radio ledger,
independent of the compatibility transcript view. The authoritative record,
query, replay and coverage shapes are in
[`context.schema.json`](../../contracts/context.schema.json). `GET /v1/transcripts`
keeps its existing schema; it is not a mission-history or completeness API.
Historical radio projections are rebuilt from the bounded ledger rather than
retained in separate per-mission radio buffers.

`POST /v1/context/query` with a radio query returns newest captures first.
Explicit mission scope permits last-recorded lookup after source loss; current
scope requires an active observed mission. Both validate the request's current
Core/mission fence, while seat-only revisions do not invalidate history pages.
Unknown-association captures cannot be queried by mission or reassigned later.

Core retains at most 500 records and 2 MiB of serialized record bytes across
missions. Each record fits 4,096 serialized UTF-8 bytes, including JSON escaping.
Oversize text becomes a null-text omission with its original byte count;
the history API never returns a shortened clearance. Oversize labels become
null. Record IDs are unique Core-instance/capture-sequence identities, unrelated
to upstream event IDs. Communicator IDs are producer-namespaced, never assumed
aircraft unit IDs; missing/zero IDs and unproved audience remain unknown.
Capture time is Core-local monotonic time. Final captured text and unobserved
audio do not establish playback completion, hearing or pilot acknowledgement.

Every history or sync page contains at most ten whole records and 8,192 bytes
including the envelope. The opaque cursor pins filters, ordering and the initial
high-watermark; later captures do not enter that snapshot. Handles expire after
60 seconds from initial snapshot creation and use a bounded 128-handle LRU.
Known capture gaps, source loss, global retention eviction and oversize omissions
remain explicit coverage qualifications. Instance-wide flags are conservative:
they may qualify a mission even when the missing capture's mission is unknown.

For replay, subscribe to the authenticated event stream first and buffer live
`context_event` radio records. Request `POST /v1/context/radio-sync` with the
current mission binding and the previous Core-instance/sequence pair, or null
on cold attach. Core atomically snapshots high-watermark H and returns ascending
replay pages up to H. Cold attach replays at most the newest 100 records and
qualifies omitted earlier history. A different Core instance forces cold attach
with restart and replay-gap coverage. Deduplicate replay/live overlap by record
ID; after draining replay, apply buffered captures above H. Consumer buffering
is bounded to 100 records/256 KiB; overflow requires a new handoff with a gap.
A captured radio record may carry `received_at_unix_ms`, the Core receipt
time in Unix milliseconds, and `game_time`, the producer's capture-time
observation. Its `elapsed_s` counts seconds in the mission. Optional
`mission_start_s` supplies the clock offset for a time of day modulo 24 hours.
Older records may omit both fields. Paused simulation time can repeat across
records. The capture sequence and record ID still identify each transmission.

The [interaction model](../specs/interaction-model.md#relevant-captured-traffic)
owns selection and user-visible meaning. This protocol never causes speech on
capture.

Malformed radio reads return HTTP 400, changed binding 409, expired/evicted
cursor 410, and unsupported protocol 426. Error envelopes have null data and no
cursor; restart from the retained range rather than claiming completeness.
Successful reads, partial coverage and no match use HTTP 200. Source-unavailable
history is last recorded evidence, not proof of the latest transmission.
Auth and origin restrictions are the same as other Core HTTP endpoints.

**Example (final done — text may be omitted):**
```json
{
  "type": "transcript",
  "speaker": "kiki",
  "is_final": true
}
```

### Audio Streaming (Dedicated Connection)

The dedicated audio WebSocket avoids control-plane head-of-line blocking (see
[ADR-013](../adr/core-rio-audio-transport.md)). The
[media profile](../../contracts/rio-audio-output-v1.json) owns binary operations,
limits and version; the [envelope schema](../../contracts/rio-audio-output.schema.json)
owns authentication, readiness, receipts, terminals and heartbeat messages. The
existing tool handshake version remains independent of the media version.

Rio waits for Core readiness and its connection identity before beginning an
output. Begin sequences are consecutive within that connection. Data offsets
advance by accepted source samples; Final seals the current owner. A captured
RetireThrough cutoff retires earlier owners without targeting a successor, while
Abort addresses one owner. Old shaped owner operations have no effect; malformed
frames, future sequence gaps and invalid current-owner offsets close media.
Core final receipt acknowledges queuing, while a terminal reports drained or an
abort reason. Neither a successful send nor final receipt proves playback.

Both peers send an application ping every two seconds when no ping is outstanding.
Only the matching nonce and connection identity satisfy it within five seconds.
Setup expires after ten seconds. A setup or heartbeat timeout closes the incarnation; unconfirmed deliveries resolve as transport lost.
The separate control connection cannot renew media liveness.

#### Terminal playback checkpoint

`source_samples` counts the contiguous prefix Core accepted for the output.
A `drained` terminal means the mixer consumed the end marker. The optional
`playback_checkpoint_source_samples` estimates the played prefix in 24 kHz source
samples, measured from the beginning of the matching `connection_id` and
`output_seq`. The runtime uses that output identity. Rio maps it to the
originating assistant item and content segment. If that mapping is ambiguous,
Rio treats the playback position as unknown.

The runtime freezes one immutable snapshot per terminal. On interruption it
freezes the estimate when the owner retires. On drain it includes only an
estimate already eligible at drain. It omits the field when no eligible
marker exists. An explicit zero requires evidence that the played prefix is
zero. A checkpoint supports partial truncation only. Exact playback
completion cannot be inferred from a checkpoint or mixer drain.
Windows Integration's [v4 normal playback completion](rio-voice-v4.md) uses a
separate CPAL timing estimate. Core terminal and checkpoint semantics remain as
defined here.

For a matching output, Rio must validate the checkpoint against
`source_samples` before using the terminal. The value must be at most the
accepted count. This check supplements the schema's nonnegative safe-integer
bound. An out-of-range value makes the terminal invalid. Rio may retain the
snapshot for the current item after the runtime releases its slot. A replacement
output, a change of current item, or loss of the route invalidates the snapshot.

The checkpoint uses the existing version 1 terminal envelope. Roll it out
with matched Core and Rio builds because older receivers can reject the added
property.

```json
{
  "type": "audio_terminal",
  "version": 1,
  "connection_id": "550e8400-e29b-41d4-a716-446655440000",
  "output_seq": 3,
  "source_samples": 24000,
  "playback_checkpoint_source_samples": 12000,
  "outcome": "aborted",
  "reason": "interrupted"
}
```

With the rest of this terminal unchanged, the following examples apply to
`playback_checkpoint_source_samples`.

| Value | Result |
|-------|--------|
| Omitted | Playback position is unknown. |
| `0` | Valid when zero is supported by playback evidence. |
| `12000` | Valid partial estimate. |
| `24000` | Valid at the accepted bound. Playback completion remains unconfirmed. |
| `24001` | Schema-valid integer. Rio must reject the terminal because the estimate exceeds the accepted prefix. |
| `-1`, `0.5`, `9007199254740992`, `null` | Invalid under the schema. |

## SSE State Streaming

The Core provides a high-efficiency state and telemetry stream using Server-Sent Events (SSE). This is separate from the bidirectional tool IPC.

| Channel | Protocol | Port | Purpose |
|---------|----------|------|---------|
| **Control IPC** | WebSocket | 7200 | JSON-only: command execution, transcripts, status, capability mirror |
| **State Stream**| SSE | 7201 | Unidirectional high-frequency state updates |
| **Audio IPC** | WebSocket | 7202 | Owned binary audio and bidirectional media notifications (independent read loop) |

### SSE Endpoint: `GET /v1/stream`

Direct Core clients can subscribe to **lanes** (SSE `event` types). Each event contains a JSON [StreamFrame](../../contracts/stream-frame.schema.json).
Every outer frame uses that schema's shared `schemaVersion` definition; nested
DCS-BIOS delta payloads use their own schema's `version` default.

`GET /v1/stream` also accepts optional query parameters:
- `subscribe`: comma-separated initial DCS-BIOS control IDs for per-client delta delivery. The exact value `context` selects the context-only stream. It delivers a bootstrap snapshot, context events (snapshots, captured radio records and mission timer completions), and resync notices. On disconnect, a sequence gap or a resync notice, a direct context client should fetch a fresh snapshot from `GET /v1/state` and reconnect. This restores current context. Recovering missed radio records requires the separate radio history replay protocol.
- `client_id`: caller-supplied SSE client identifier. If omitted, the Core generates one.

Use the same `client_id` when calling `POST /v1/subscriptions` for incremental updates.

#### Lanes
- **telemetry**: High-frequency (4Hz) kinematic and flight phase updates. Payload is a flat `ContextSnapshotV2` serialization (`bios` / `gauges` / `lua` / `derived`); the `derived` object carries `phase` (PascalCase `FlightPhaseName`), `phase_confidence`, and `power_state`. Constrained by `urn:kiki:telemetry-payload`. `gauges` carries source-bound cockpit indications separately from physical Lua telemetry, including raw outputs, units, provenance and explicit unavailable states. Optional `categorical_state` carries named display states; `reading_bracket` carries adjacent painted marks in reading units. Expiry or disconnect clears both alongside numeric readings. Clients must replace this batch on updates and clear it when a legacy payload omits it. Clients that build prompt context should use qualified primary fuel-total (`lb`) and IAS (`knots IAS`) readings only when the batch source matches, DCS-BIOS is connected and non-stale, and the batch and output are available. Preserve cockpit-indication and supported estimate qualifications, with Lua IAS taking precedence as physical telemetry. Missing or invalid readings omit that contribution; managed raw BIOS numerics do not provide a fallback. The literal BINGO warning boolean remains independent.
- **state**: Differential updates to the cockpit state or communications context. Each payload carries a `kind` discriminator:
  - `kind: "comms"` — VAICOM communications context update (schema: `urn:kiki:state-comms-payload`). Optional `roster_observed` is true when the current VAICOM snapshot contains a recipient field, even an empty map; absence from an older producer means unknown. Source or mission replacement clears the observation. Strict older consumers must update their schema to accept the new field.
  - `kind: "dcs_bios_delta"` — per-client DCS-BIOS subscription delta (schema: `urn:kiki:state-delta-payload`)
- **event**: Discrete system or game events (e.g., mission start, landing detected).
- **status**: Source connection health and epoch changes.

### Subscription Updates: `POST /v1/subscriptions`

Clients can update their subscribed DCS-BIOS control IDs without reconnecting the SSE stream.
`GET /v1/stream` handles initial registration, while
`POST /v1/subscriptions?client_id=<id>` applies incremental `subscribe` /
`unsubscribe` changes for that same connected SSE client.

## Capability Stream

When `capability_stream_v1` is enabled on both peers, the command socket also carries a lightweight
mirror of current callability state.

Direct clients that maintain a capability mirror should request a snapshot at
session start and request another if snapshot or delta sequence numbers become
invalid. Go Rio receives scoped capabilities and context in Integration's
[DCS Core publications](rio-voice-v4.md#dcs-core-relay).

- `capability_request` asks Core to send a fresh snapshot.
- `capability_snapshot` publishes the full current set of `CallabilityEntry` records.
- `capability_delta` publishes only changed entries when callability, blocked reason, or cooldown changes.

This stream is separate from the SSE state feed: it reflects command availability, not cockpit or
telemetry state directly.
Because capability entries use the same Core validation path as `tool_request`, an annotated catalog intent can appear with `callable: false` and `blocked_reason: "PHASE_BLOCKED"` when the current confident flight phase is outside its `allowed_phases`. Unannotated intents and `SYS.*` intents are not phase-blocked.

### Reconnection and History
The Core retains recent frames across replay-ring lanes, even without connected
clients, with ceilings of 1,024 frames and 8 MiB of compact serialized full-frame
JSON. Oldest frames are evicted until both ceilings hold. This measures retained
serialization size; it does not bound process heap, allocator overhead, live
channels, or other state copies. History duration depends on payload size: full
gauge batches can require reconnecting clients to fetch a snapshot sooner.
Clients request replay with the `Last-Event-ID` HTTP header.

Direct clients that cache gauge readings should refresh `GET /v1/state` on
`source_connected`, `source_stale` and `resync_required`. Withdraw numeric and
categorical readings before callbacks until a validated snapshot installs
source health and gauges together. Telemetry and human-readable messages
cannot establish source health. A failed fetch or an obsolete connection
cannot restore readings.

Skip buffered health notifications only when the snapshot covers both source
status and revision. Staleness can change at the same revision. For uncovered
health or resync notices, obtain a snapshot requested after receipt before
publishing buffered state. Preserve transient event delivery and acknowledgement
order across refreshes.

`source_epoch_changed` from [`emit_status`](../../crates/kiki-api/src/stream.rs)
reports ordinary progress.
[`touch_source`](../../crates/kiki-api/src/world_model/mod.rs) increments the
source epoch on every update. Direct clients can deliver and log these frames without
starting or extending synchronization, withdrawing readings, or delaying
acknowledgement. Epoch progress does not invalidate a pending snapshot.
Newer buffered telemetry can follow it while the snapshot supplies source health.

Go Rio does not open this SSE stream or fetch Core snapshots. After attachment
loss, Integration authenticates a new connection and publishes freshly verified
context and capabilities. Recovery never replays invocations. See the
[DCS Core relay](rio-voice-v4.md#dcs-core-relay) for withdrawal and replacement
on a surviving attachment.

Direct SSE clients use these replay rules with `Last-Event-ID`.

- If the requested ID is retained, the Core replays the following retained frames
  in order.
- A frame larger than 8 MiB is still delivered live, but is not retained and clears
  earlier history. Replay never crosses this missing-history gap; later retained
  contiguous history can be replayed normally.
- If the requested ID is too old or unknown, the Core sends a `resync_required`
  status frame, indicating the client should fetch the full state from
  `GET /v1/state`.
- No ID, a future ID, or the current sequence ID requires no historical frames.
  An empty history after an oversized frame still requires resync for older IDs.

### Example Stream Frame
```json
{
  "type": "telemetry",
  "schema_version": "1.0.0",
  "seq": 1234,
  "snapshot_seq": 42,
  "observed_at": "2026-02-15T12:00:00.001Z",
  "source_epoch": {
    "dcs_bios": 7,
    "vaicom": 3,
    "dcs_lua": 0
  },
  "payload": {
    "kinematics": {
      "indicated_airspeed_kt": 350.5,
      "altitude_ft": 15000.0
    }
  }
}
```

## IPC Authentication

All IPC endpoints require a startup-generated auth token, except `/health` which
remains unauthenticated as a readiness probe. See
[ADR-011](../adr/ipc-authentication.md) for the full decision record.

### Token Distribution

At startup, the Core either uses the `KIKI_IPC_TOKEN` environment variable
(if set) or generates a new 32-byte random token. When a `data_dir` is
configured, the token is written to `<data_dir>/ipc-token` regardless of
source. Consumers resolve the token from `KIKI_IPC_TOKEN` (takes precedence)
or from the `<data_dir>/ipc-token` file.

### HTTP Authentication (Port 7201)

All `/v1/*` endpoints require the `Authorization: Bearer <token>` header.
Requests without a valid token receive HTTP 401:

```json
{"error":{"code":"AUTH_REQUIRED","message":"Valid Authorization: Bearer <token> header required"}}
```

### WebSocket Authentication (Port 7200)

The `auth_token` field is an additive optional field on the existing
`RioEnvelope::Handshake` message. Clients include it; servers validate it.
The server's outbound handshake does not include `auth_token` (client-to-server
only).

```json
{
  "type": "handshake",
  "version": "0.1.0",
  "role": "rio",
  "capability_stream_v1": true,
  "auth_token": "<token>"
}
```

Auth is verified **post-upgrade**, inside the first inbound envelope. On
version mismatch or token rejection, the Core sends a `shutdown` envelope
(see below) and then a graceful WebSocket Close frame before tearing down
the TCP connection.

### Audio WebSocket Authentication (Port 7202)

The first inbound text frame is the media handshake defined by the
[envelope schema](../../contracts/rio-audio-output.schema.json). It includes the
existing tool-contract version, the `rio_audio` role and media version; the token
is required when Core is configured with one. After authentication Core sends
`audio_ready`. Authentication or version failure closes the media connection;
Rio retries through audio backoff while control remains connected.

> Rio's cloud-speech audio endpoint (`ws://localhost:8080/audio`) is a
> **separate** server inside Rio and is not part of the Core↔Rio IPC — it
> authenticates differently and is documented with the desktop-Rio audio
> surface, not here.

### Graceful Shutdown Envelope (Server → Client)

Immediately before a graceful WebSocket Close, the Core MAY send a
`RioEnvelope::Shutdown` text frame so Rio can distinguish fatal failures
(latch, stop reconnecting) from transient ones (keep retrying):

```json
{"type": "shutdown", "reason": "<reason>"}
```

Current reason vocabulary (source of truth: `DisconnectReason` in
`crates/kiki-runtime/src/runtime/ws_inbound.rs`):

| Reason                  | Rio disposition | Meaning |
|-------------------------|-----------------|---------|
| `version_mismatch`      | **FATAL** (latch) | Client contract version does not match Core's. Permanent until one side is upgraded. |
| `auth_failed` | **TRANSIENT** (retry) | Token missing or invalid. File discovery can race startup. A fixed incorrect token needs correction. See [IPC authentication](../adr/ipc-authentication.md). |
| `pre_handshake_message` | **FATAL** (latch) | Client sent a non-handshake envelope before authenticating. Indicates a Rio bug — no recovery without a code change. |
| `invalid_frame`         | **FATAL** (latch) | Client sent a structurally-invalid frame that Core could not process: oversized text (> `MAX_INBOUND_TEXT_BYTES`, any auth state), or one of the following **pre-auth only** conditions — invalid JSON, unknown envelope `type`, envelope schema mismatch, or a binary frame on the control port. Authenticated invalid-JSON/schema and unknown-type frames are silently logged-and-ignored (forward-compat for additive envelopes). Consolidated umbrella reason; the specific cause is logged Core-side. A compatible Rio build never produces any of these, so Rio latches to surface the bug rather than burn reconnect cycles. |

Server-side response backpressure or a closed response channel closes the connection without
a client-fault shutdown reason. Rio reconnects and treats pending execution as uncertain; it
does not replay the request.

Forward compatibility: Rio treats any unknown reason string as **transient**
(safe default). Update this table and affected consumers when adding reasons.

**Pre-authentication envelope vocabulary is frozen.** Rio MUST NOT send any
envelope type other than `handshake` before the Core handshake round-trip
completes. New envelope types are introduced post-auth only, so older Cores
log-and-ignore them (forward-compat) rather than latch on `invalid_frame`.
This is why `invalid_frame` is FATAL: a compatible Rio will only ever produce
the trigger conditions as a result of a Rio bug, never as a result of a
legitimate protocol evolution.

Direct clients should check the server handshake version even if the
shutdown frame is lost during disconnect.

## Env Propagation (Supervisor-Spawned Rio)

The [supervisor tests](../../crates/kiki-runtime/src/supervisor/process.rs)
retain `inject_core_network_env` under `#[cfg(test)]` to exercise dial-host
normalization for compatibility clients. These test URLs are not production
launch instructions. Supervised Go Rio receives scoped publications from
Integration over the [verified relay](rio-voice-v4.md#dcs-core-relay).
Core validates calls against its current binding before execution.

## Invariants & Edge Cases

- **Ports**: The Rust Core listens on a control WS port (default `7200`, JSON-only; override via `core.ws-port` / `CORE_WS_PORT`), an HTTP/SSE port (default `7201`; override via `core.http-port` / `CORE_HTTP_PORT`), and an audio WS port (default `7202`, owned binary operations and JSON notifications; override via `core.audio-ws-port` / `CORE_AUDIO_WS_PORT`). All three ports are resolved once at bootstrap into a single `NetworkConfig` snapshot.
- **Trace Correlation**: All request-response pairs MUST share the same `trace_id`.
- **Reconnect behavior**: Re-establish a verified attachment and current publication before admitting new calls.
- **Port Conflicts**: If the configured control WS port is occupied, the Core will log an error and exit; it does not automatically hunt for open ports to ensure predictability.

For field-level validation, always defer to schemas in [contracts/](../../contracts/).


## Offline two-process preparation

The explicit headless simulation uses the same control and HTTP/SSE contracts
with a fixture IPC token and loopback listeners. The Windows
[IPC smoke test](../ci/pipeline-architecture.md#isolated-ipc-smoke-qualification)
exercises authenticated state and control against a test peer.

The simulated executor retains completed action trace fingerprints in memory
for the Core process lifetime, up to 1,024 entries. A duplicate trace with the
same request returns the prior result; a conflicting request is rejected. This
bound applies to simulation and does not establish durable idempotency for live
DCS adapters. A timeout or connection loss after dispatch leaves the outcome
unknown. Speech cancellation does not undo execution.

## Qualified read-only cockpit catalog

`GET /v1/context/catalog` serves the immutable metadata projection described by
[the catalog schema](../../contracts/cockpit-catalog.schema.json), including its
request definition. It uses the HTTP API's existing bearer-token middleware and
deny-all CORS policy. It never calls action validation or command dispatch.

A first request supplies the aircraft ID and may omit the profile revision to
discover the current catalog. Subsequent pages supply that returned revision and
the opaque cursor verbatim. Pages contain complete rows in stable identifier and
output-index order, bounded to 64 entries and 65,536 serialized UTF-8 bytes,
including the envelope. Consumers keep the catalog outside the model prompt.
The profile revision is a deterministic, non-security cache identity covering
loaded definitions, the reviewed mapping and reconstruction profile/semantics.
Catalog replacement invalidates every old cursor, including replacement by an
identical profile. A continuation never silently switches revisions.

Aircraft/profile mismatch or a stale/unknown cursor returns HTTP 409 with
`profile_changed` and no controls. Malformed, unknown, oversized or empty query
parameters return HTTP 400 with `invalid_request`; a cursor without its profile
revision is invalid. A missing or unsupported configured catalog returns
`unavailable`/`unsupported`, with no controls or cursor. This catalog endpoint
alone does not advertise the complete context protocol or imply availability of
mission-bound query endpoints.

Each output retains its own identity; a null output index represents an
input-only control whose reading is unavailable. Reviewed systems and seats come
from [the aircraft metadata map](../../contracts/aircraft/f-14/cockpit-metadata.json),
not DCS-BIOS categories. Unreviewed entries retain their BIOS descriptions,
empty reviewed system membership and no interpretation. Their `shared` seat is
a catalog-wide fallback, not evidence that a control exists in both cockpits.

Metadata describes potential interpretation, not a current reading. A reviewed
numeric unit or enum label is exposed only for the matching loaded output
specification. Extra or drifted outputs remain uninterpreted. Actual readings
still require the reconstruction source, aircraft, receipt and validity gates;
selected positions and warning lamps do not establish operational system health.

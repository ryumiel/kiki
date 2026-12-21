# Flight, Ground Crew, Jester, and JTAC Intents

> Status: active
> Scope: non-ATC comm intent families

## Canonical intent definitions

- Flight intents: [../../../contracts/intents/common/flight.json](../../../contracts/intents/common/flight.json)
- Ground Crew intents: [../../../contracts/intents/common/groundcrew.json](../../../contracts/intents/common/groundcrew.json)
- Jester intents: [../../../contracts/intents/f-14/jester.json](../../../contracts/intents/f-14/jester.json)
- JTAC intents: [../../../contracts/intents/common/jtac.json](../../../contracts/intents/common/jtac.json)

## Input model references

- ICS and radio gating behavior: [../../adr/intent-routing-radio-gating.md](../../adr/intent-routing-radio-gating.md)
- Recipient class map: [../../../contracts/intents/_recipient_map.json](../../../contracts/intents/_recipient_map.json)


## Jester control priority

The conversation provider passes the pilot's intent and semantic parameters
through `execute_jester`. Core owns the control path. Keep one tool operation
for the same pilot request, regardless of how Core carries it out.

When mapping an operation, choose the first verified path that preserves the
request in the current aircraft, seat and mode:

1. Use a native Jester command.
2. Use the Jester menu so Jester can coordinate related controls.
3. Use PROXY for a capability or precision that Jester commands and menu
   options cannot express.
4. Use DCS-BIOS writes only for remaining gaps after verifying that the
   setting persists without fighting Jester or the aircraft systems.

This order guides selection before dispatch. A blocked, failed or unconfirmed
action does not authorize retrying through another path. Never pause Jester
implicitly or repeatedly write a setting that the simulator restores.
DCS-BIOS and Export reads can verify effects at any priority.

For a combined operation, confirm each prerequisite with fresh observations
before continuing. Stop if the context changes, evidence is missing or stale,
or the observed state disagrees with the intended intermediate result.
For example, if a Jester preset must narrow the radar scan before a PROXY
adjustment, verify the scan width before moving the center. Report any
confirmed partial change separately from the requested final effect.

## Jester direct controls

For a supported F-14, `execute_jester` accepts an explicit radar range
(Auto, 25, 50, 100, 200 or 400), VSL High or Low, and ground or aircraft
stabilization. Each intent takes no additional arguments. Ask for clarification
when a range request could refer to another display or lacks a setting.
Core queues one Jester device action, without opening the wheel. A `queued`
result confirms admission only. Range selection does not confirm target range.

Direct steerpoint selection accepts SP1, SP2, SP3, fixed point, initial point,
surface target, home base or manual. It does not write coordinates. Keep these
requests distinct from next/previous waypoint and navigation status reads.
Jester radio check and loud-and-clear responses are crew actions over ICS;
they do not advance a checklist or contact an external recipient.

For an explicit forward STT request, preserve the pilot's choice of unfiltered,
enemy or friendly lock ahead. Never substitute a forward lock for a request
to track a specific unit, bearing or track number. The simulator's `AirTarget`
mission names are distinct from live radar track identifiers. Neither queue
admission nor a selected TID track proves that the requested lock succeeded.

In confirmed RWS or TWS MAN, a pilot can select center or an absolute signed 20 percent
position on either the azimuth or elevation knob. Each preset changes one
axis. Do not infer a preset from a clock direction, degrees, an unsigned
percentage or a relative movement. Never switch radar modes implicitly.
For an explicit absolute elevation such as “set radar elevation to minus three
degrees”, use `JESTER.RADAR_ELEVATION_DEGREES` with `degrees: -3`. Accept
whole degrees from −74 to +54 in the same two modes. For “raise by three
degrees”, ask for the absolute setting. Do not round, clamp or infer an
azimuth angle. The knob position alone cannot establish the actual antenna
direction.

For an explicit absolute scan center use `JESTER.RADAR_AZIMUTH_DEGREES`.
Accept whole degrees from −55 (left) through +55 (right) in RWS and
−45 through +45 in TWS MAN. For explicit nose-relative clock requests,
accept 11, 12 or 1 o'clock. Ask for a supported angle for other directions.
Preserve the current half-width when the absolute center plus effective
half-width fits within 65°. In TWS MAN the minimum effective half-width
is 20° even with a 10° selector. Block the unverified 65° TWS setting.
At zero, restore the mode's default half-width (RWS 40°, TWS MAN 20°).
When the current width prevents the move, select a same-side Jester preset
that accommodates the target. Verify both the resulting center and width
before applying any remaining correction with the native Jester command.
Only navigate a recognized pilot wheel. If verification fails, leave the
observed state in place and stop.

Use `JESTER.RADAR_CLSN_TOGGLE` only for an explicit toggle of collision
steering. It cannot guarantee a requested on/off state. `JESTER.RWR_BIT`
requests a radar warning receiver self-test. A return of the test switch to
OFF does not establish a passing result. Never repeat either action to
verify the outcome.

## Jester PROXY behavior

Jester commands use ICS and retain the existing routing, eligibility and queue
admission rules. Pause/resume controls AI activity; silence/unsilence controls
speech and remains a separate action.

The pilot can enable or inhibit LANTIRN auto-designation, pause or resume
Jester, request tracking of a numbered mission unit or zone, and stop tracking.
Tracking requires an explicit integer mission index from 1 through 100. A
missing or invalid index is rejected without queueing an action. Fixed actions
reject an index. Callers cannot choose raw PROXY devices, commands or values.

Unit index 1 refers to `LantirnTarget01`, index 99 to `LantirnTarget99`, and
index 100 to `LantirnTarget100`. Zones use `LantirnZone` with the same suffixes.
These are mission-editor names, not arbitrary DCS unit IDs. Kiki does not infer
that the named object exists. Unit and zone tracking are mutually exclusive;
stop tracking releases either mode and returns Jester to normal operation.

The conversation tool asks for clarification when the pilot omits a tracking
index. A queued response confirms admission only; it does not confirm target
acquisition or a change in DCS. Voice feedback must preserve this distinction.
Other installed PROXY controls are outside this behavior; channel tuning is specified below.

### Contract authority and acceptance

The [intent catalog](../../../contracts/intents/f-14/jester.json) owns intent
IDs and recognition phrases. The [aircraft command catalog](../../../contracts/aircraft/f-14/commands.json)
and its [schema](../../../contracts/schemas/aircraft-commands.schema.json) own
the device mappings and parameter encoding. [Core–Rio IPC](../../ipc/core-rio.md)
describes request handling; future changes must preserve Core's authority over
encoding and the serial queue's freshness and admission gates.

Verification must cover all fixed actions, unit and zone indexes 1, 99 and 100,
stop/release, malformed and missing indexes, raw override rejection, ICS gating,
and preservation of existing direct/menu actions. Provider proposals and
serialized UDP output must agree on the index's meaning. In-mission tracking
verification requires the corresponding named mission object.

Evidence pointers: the installed Heatblur F-14 manual's **JESTER set commands**
section (`UI/Manual/dcs/jester_set_commands_ab.html`) and
`Cockpit/proxy_device.lua` establish the external semantics by source inspection.
The [runtime journey tests](../../../crates/kiki-runtime/src/runtime/journey_tests.rs)
and [historical Rio tool tests](https://github.com/ryumiel/kiki/blob/13d9c8026c0ac7c19279d824a5d889c29000d86e/rio/src/conversation/tools.test.ts) provide
repeatable encoding, validation and admission checks. The runtime and Rio
modules own maintenance of those checks.


## Jester channel tuning

The pilot can select an ARC-182 preset channel from 1 through 30. This action
selects an existing preset; it does not accept an arbitrary MHz frequency or
change the frequency stored in that preset.

TACAN tuning requires an explicit channel from 1 through 126, X or Y band,
and T/R or A/A mode. Voice requests must ask for missing parameters rather
than infer them. Missing, fractional, string-coerced, nonfinite or out-of-range
channels and unsupported bands/modes must be rejected before queue admission.
Tuning requests must not override device identifiers, commands, encoded values
or menu sequences. Existing ICS/phase eligibility, freshness checks, serialized
execution and queued-only admission feedback remain applicable.

The legacy TACAN wheel-menu intent remains available. A transcript that supplies
TACAN tuning parameters selects direct tuning and must not fall back to the
wheel when those parameters are incomplete or invalid. The bare legacy menu
request retains its behavior.

The CLI preserves its preset command, TACAN T/A mode flag and A/A alias. It
supports both bands with X as the CLI default; the CLI's existing default mode
is T/R. CLI and runtime actions must agree on numeric encoding while retaining
their separate transport and eligibility paths. Neither a queued response nor
a successful UDP send establishes simulator acceptance or a tuned cockpit.

The [aircraft catalog](../../../contracts/aircraft/f-14/commands.json) and
[schema](../../../contracts/schemas/aircraft-commands.schema.json) own execution
metadata. The [intent catalog](../../../contracts/intents/f-14/jester.json) owns
IDs and phrases; [Core–Rio IPC](../../ipc/core-rio.md) explains the request.
[CLI guidance](../../tools/kiki-cli-jester-tuning.md) owns
operator flags and defaults.

Acceptance checks cover radio presets 1, 15 and 30; TACAN channels 1, 8, 63 and
126 in both bands and modes; malformed/missing inputs; recognition specificity;
CLI defaults/aliases; and real serialized UDP actions through normal runtime
admission. Existing direct, LANTIRN and wheel-menu commands must keep working.

Evidence: the installed Heatblur F-14 manual's **JESTER set commands** section
(`UI/Manual/dcs/jester_set_commands_ab.html`) defines both numeric encodings;
the ARC-182 and TACAN system chapters define channel availability. These sources
were checked for DCS 2.9.30.28738. Repeatable verification belongs to the
[shared encoder tests](../../../crates/kiki-dcs/src/vaicom/jester/tuning.rs),
[CLI tests](../../../crates/kiki-cli/src/vaicom.rs),
[runtime journey tests](../../../crates/kiki-runtime/src/runtime/journey_tests.rs)
and [historical Rio tool tests](https://github.com/ryumiel/kiki/blob/13d9c8026c0ac7c19279d824a5d889c29000d86e/rio/src/conversation/tools.test.ts). The runtime,
tools and Rio modules own ongoing conformance; live DCS acceptance is separate.

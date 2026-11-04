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
Radio/TACAN tuning and other installed PROXY controls are outside this behavior.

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
and [Rio tool tests](../../../rio/src/conversation/tools.test.ts) provide
repeatable encoding, validation and admission checks. The runtime and Rio
modules own maintenance of those checks.

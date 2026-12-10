# ATC and Carrier Intents

> Status: active
> Scope: ATC and carrier comm intent family

## Canonical intent definitions

- ATC intents: [../../../contracts/intents/common/atc.json](../../../contracts/intents/common/atc.json)
- Carrier intents: [../../../contracts/intents/common/carrier.json](../../../contracts/intents/common/carrier.json)

## Runtime behavior references

- Routing and gating decisions: [../../adr/intent-routing-radio-gating.md](../../adr/intent-routing-radio-gating.md)
- VAICOM protocol context: [../../ipc/vaicom-dcs-udp.md](../../ipc/vaicom-dcs-udp.md)

## Compatibility rules

- Field schemas and reason codes come from contracts, not this page.
- If details differ between narrative docs and JSON definitions, the JSON definitions are authoritative.

## Unsupported carrier calls

The following recognized requests remain unsupported by the inspected outgoing
DCS/VAICOM pilot-message interface. Keep their canonical IDs and phrases so an
unsupported request receives explicit feedback rather than disappearing from
recognition. The catalog descriptions state each disposition; they do not
promise future implementation.

| Intent | Disposition |
| --- | --- |
| `COMMS.CARRIER_BOLTER` | The verified bolter message is an LSO announcement, not a pilot report. |
| `COMMS.CARRIER_WAVEOFF` | Verified waveoff messages are LSO instructions, not a pilot acknowledgement. |
| `COMMS.CARRIER_DECLARE_EMERGENCY` | No matching native pilot declaration is verified; an RI65 fuel warning is not a carrier emergency call. |
| `COMMS.CARRIER_REQUEST_TAXI_TO_CAT` | Runway/takeoff taxi, ground-crew launch and salute are distinct actions, not a verified taxi-to-catapult request. |

These dispositions are bounded to installed DCS **2.9.30.28738** radio menus and
the pinned VAICOM message table with DCS **2.9.15.9408** baseline. The
[message-identity evidence](../../ipc/vaicom-dcs-udp.md#carrier-message-identity)
owns the source references and direction distinctions. This does not claim that
other simulator versions or interfaces cannot provide such actions. Supporting
one requires evidence of the outgoing pilot action and its recipient semantics;
similarly named incoming messages are not substitutes.

### Conditional VAICOM mission actions

VAICOM can also import mission-provided F10 menu actions. Its AIRBOSS aliases
map “Declaring an Emergency” to an imported “Emergency Landing” action. This is
conditional on the mission exposing that action and menu import finding it;
it is not a fixed carrier radio-message mapping. Mission-specific taxi-clearance
menus likewise do not establish taxi-to-catapult semantics.

Kiki's carrier intent path does not currently import or execute those dynamic
mission actions. Keep these native-message dispositions separate from VAICOM's
conditional F10 support and from incoming LSO announcements. Do not resolve an
emergency request to a guessed action index or infer a menu from a phrase alone.
The [integration evidence](../../ipc/vaicom-dcs-udp.md#carrier-message-identity)
identifies the distinct VAICOM execution mechanism.

### Required behavior

- Preserve recognized phrases and omit unverified message metadata and menu
  sequences. Never fabricate a numeric ID or silently execute a neighboring call.
- Capability snapshots retain all four entries with `callable=false` and
  `blocked_reason=NOT_IMPLEMENTED`, including when filtered to Carrier and when
  the current radio context would otherwise permit carrier calls.
- Normal requests and the CLI validation bypass return a blocked outcome with
  `NOT_IMPLEMENTED` before queue admission or VAICOM transmission.
- The provider's curated communication tool does not advertise these IDs and
  rejects proposals for them before dispatch. This provider restriction does not
  remove the catalog's recognized-command feedback.

### Verification expectations

[Runtime capability tests](../../../crates/kiki-runtime/src/capabilities.rs)
check emitted availability, using a mapped carrier call as a positive control.
[Command journeys](../../../crates/kiki-runtime/src/runtime/journey_tests.rs)
check recognition, explicit catalog disposition and voice/CLI rejection without
queue admission. [VAICOM adapter tests](../../../crates/kiki-dcs/src/vaicom/intents.rs)
check direct and ordinary rejection without a UDP packet and retain mapping
completeness/parity regressions. [historical Provider tests](https://github.com/ryumiel/kiki/blob/13d9c8026c0ac7c19279d824a5d889c29000d86e/rio/src/conversation/tools.test.ts)
check advertisement and rejection before dispatch.

Live verification, when requested, checks a real DCS connection and safe
unsupported feedback. A rejection cannot establish a bolter, waveoff, emergency
or taxi action in the simulator; no such action is expected from these requests.

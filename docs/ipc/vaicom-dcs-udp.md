# VAICOM <-> DCS UDP

## Port Overview

| Port | Protocol | Direction | Purpose |
|------|----------|-----------|---------|
| 33491 | UDP | Client → DCS | `mission.player.aicomms`, `mission.player.devicecontrol`, and `mission.player.requestupdate` |
| 33492 | UDP | DCS → Client | State broadcast (chunks 1-11; chunk 12 reserved) |
| 44111 | UDP | DCS → Client | Radio events |

## Port Ownership

| Port | Owner When VAICOM App Running | Owner When Using Kiki |
|------|-------------------------------|--------------------------------------|
| 33491 | DCS (via Export.lua forward) | DCS (via Export.lua) |
| 33492 | **VAICOM Pro App** | Standalone state diagnostics |
| 33334 | DCS (RadioCommandDialogsPanel) | DCS (patched scripts) |
| 44111 | **VAICOM Pro App** | Standalone event diagnostics |

## Communication Flow

```
┌──────────────────┐         ┌─────────────────┐         ┌─────────────────┐
│  Client (Kiki)   │         │  VAICOM Pro App │         │      DCS        │
│                  │         │  (VoiceAttack)  │         │  (Patched Lua)  │
└────────┬─────────┘         └────────┬────────┘         └────────┬────────┘
         │                            │                           │
         │ RequestUpdate ──────────►  │                           │
         │    (33491)                 │  Forward ───────────────► │
         │                            │   (33334)                 │
         │                            │                           │
         │                            │  ◄─── sendupdateall() ────│
         │                            │        (chunks 1-11)      │
         │  ◄──── State Chunks ───────│                           │
         │         (33492)            │                           │
```

Standalone diagnostics can request and inspect the legacy UDP outputs directly.
Core sends the same `RequestUpdate` command but takes state and radio captures
only from the [producer bridge](#producer-bridge-transition).

```
┌──────────────────┐                                     ┌─────────────────┐
│ Kiki diagnostics │         UDP Direct                  │      DCS        │
│                  │◄───────────────────────────────────►│  (Patched Lua)  │
└────────┬─────────┘                                     └────────┬────────┘
         │                                                        │
         │ RequestUpdate (33491) ──────────────────────────────► │
         │                                                        │
         │ ◄──────────────────────── State Chunks (33492) ────────│
         │                              (chunks 1-11)             │
         │                                                        │
         │ ◄──────────────────────── Radio Events (44111) ────────│
```

## Message Types

### Commands (Port 33491)

| Type | Description |
|------|-------------|
| `mission.player.requestupdate` | Request full state broadcast |
| `mission.player.aicomms` | Execute a comm intent (for example, a tanker request) |
| `mission.player.devicecontrol` | Send direct or sequenced cockpit-device actions |

Example RequestUpdate:
```json
{
  "type": "mission.player.requestupdate",
  "client": "KIKI",
  "debug": false
}
```

The current Rust adapter always includes the `debug` field on
`mission.player.requestupdate` so the VAICOM Lua side does not trip its own
settings path.

### Device-control sequence arrays

The Rust adapter emits both `extsequence` and `devsequence` on every
`mission.player.devicecontrol` message, using `[]` when a sequence is empty.
The Lua receiver iterates both arrays; omitting either can abort command
processing. Each entry carries `device`, `command` and `value`. Runtime direct
Jester commands use one `extsequence` entry and an empty `devsequence`.
PROXY controls use catalog device 1. For example a zone index of 3 produces
`{"device": 1, "command": 10013, "value": 0.03}`. Core validates and encodes
mission indexes; the UDP receiver receives only the final catalog action.
The stop action sends command 10012 with value 0, releasing both tracking modes.
The receiver queues `extsequence` before `devsequence` and executes entries
from both through the same cockpit-device action mechanism.

### PROXY channel tuning

The [aircraft catalog](../../contracts/aircraft/f-14/commands.json) maps ARC-182
preset tuning to device 1 / command 10015 and TACAN tuning to device 1 / command
10016. Runtime and CLI share [numeric encoding](../../crates/kiki-dcs/src/vaicom/jester/tuning.rs).
A TACAN request for 8Y in A/A mode emits
`{"device": 1, "command": 10016, "value": -0.0081}` as the single
`extsequence` entry with `devsequence: []`. Preset 30 emits value `0.3`.
These are serialized numeric values; trailing decimal zeros are not significant.
The [Core–Rio interface](core-rio.md#jester-tuning-parameters) carries semantic
parameters, not these raw values. Transport success supplies no cockpit-state
acknowledgment.

### Numeric command parameters

The shared [parameter builder](../../crates/kiki-dcs/src/vaicom/intent_map.rs)
serves both validated execution and the direct troubleshooting CLI. The
[Lua adapter](../../scripts/vaicom-lua/Append.Core.RadioCommandDialogsPanel.lua)
prepends a recipient communicator only when `insert` is true, then appends
the JSON `parameters` array in order.

Distance-specific reconnaissance commands in the
[flight catalog](../../contracts/intents/common/flight.json) address the whole
flight: `insert=false`, with `[5, distance_metres]`. The first value is DCS's
whole-flight selector. A selected unit supplies radio targeting, not an
individual wingman slot. The existing mile phrases mean nautical miles;
one nautical mile is 1852 metres. Exported recipient list positions are not
used as wingman selectors because missing units can compact that list.

Duration-specific check-ins in the
[JTAC catalog](../../contracts/intents/common/jtac.json) send `[duration_seconds]`
with `insert=true`; Lua produces `[recipient_communicator, duration_seconds]`.
Generic check-in retains an empty JSON parameter array.

Units and whole-flight selection were checked against DCS 2.9.30.28738's
F-14 `Entry/comm.lua` and `Config/Common/JTAC.lua`. The pinned
[VAICOM parameter construction](https://github.com/Penecruz/VAICOM-Community/blob/4fecc4b5dd51269b2c3ee9c21f6eabf376ad23a4/VAICOM/Client/Message%20construction/SetParameters.cs)
and [flight-number insertion](https://github.com/Penecruz/VAICOM-Community/blob/4fecc4b5dd51269b2c3ee9c21f6eabf376ad23a4/VAICOM/Client/Message%20construction/ConstructMessage.cs)
establish wire ordering. Upstream VAICOM's mile-labelled reconnaissance entries
use kilometre-sized values; Kiki uses the F-14 nautical-mile conversion instead.
Offline [packet tests](../../crates/kiki-dcs/src/vaicom/intents.rs) check every
distance and duration variant through both execution paths. These tests prove
serialization, not simulator acceptance.

### Carrier message identity

Bolter, waveoff, emergency, and taxi-to-catapult remain recognized voice
intents with [explicit unsupported dispositions](../specs/comms-intents/atc-and-carrier.md#unsupported-carrier-calls)
for the inspected outgoing pilot-message interface. Their catalog entries omit VAICOM message metadata. Capabilities and
dispatch return `NOT_IMPLEMENTED`; these requests never enter the command queue
or emit a UDP packet, including through CLI and direct adapter paths. This
describes Kiki's mapping coverage, not a claim that DCS cannot support these
actions through another mechanism.

The [carrier catalog](../../contracts/intents/common/carrier.json) retains
Kiki intent IDs while mapping verified actions to DCS symbolic message names.
For example, commencing uses `wMsgLeaderCommencing`, platform uses
`wMsgLeaderPlatform`, and F-14 ball calls use `wMsgLeaderHornetBall`; the latter
is the simulator's shared message name, not an aircraft-selection instruction.
Lua resolves `dcsid` through DCS's `Message` table before using the numeric
fallback. Numeric IDs come from the pinned
[VAICOM message table](https://github.com/Penecruz/VAICOM-Community/blob/4fecc4b5dd51269b2c3ee9c21f6eabf376ad23a4/VAICOM/Database/DcsMessageTable.cs),
whose recorded DCS baseline is 2.9.15.9408. Symbolic actions were also checked
against the installed DCS 2.9.30.28738 radio menus. These are source checks,
not a claim of compatibility with every DCS release.

The pinned table identifies `wMsgATCLSOBolterX3` (4376) and waveoff messages
`wMsgATCLSOWaveOFFGear`, `wMsgATCLSOWaveOFFFlaps` and
`wMsgATCLSOWaveOFFWaveOFFWaveOFF` (4352–4354) as LSO announcements. Installed
`Scripts/Speech/common.lua` distinguishes the player Navy and Navy LSO ranges;
`Scripts/UI/RadioCommandDialogPanel/Config/Common/ATC.lua` consumes bolter as a
landing-stage transition. Neither establishes a pilot report or acknowledgement.
The table's `wMsgRI65_EMERGENCY_FUEL` (4613) belongs to RI65 warning speech, not
a pilot carrier emergency declaration.

Runway/takeoff taxi messages (4101/4108) and ground-crew launch (4182) do not
establish taxi-to-catapult semantics. The ship departure hover-check menu does
contain runway taxi in its helicopter context; that is not evidence of a
fixed-wing catapult request. Installed F-14 `Entry/comm.lua` exposes launch and
salute separately. Carrier view pie-menu callbacks select crew/catapult positions
rather than supplying an equivalent outgoing pilot radio message.

The separate VAICOM mission-menu path is not a native carrier-message mapping.
In [VAICOM's AIRBOSS aliases](https://github.com/Penecruz/VAICOM-Community/blob/794416cd93082d0449b8592981a8dd01652312b0/VAICOM/Database/Aliases/Commands.cs#L498),
“Declaring an Emergency” selects “Action Emergency Landing”.
[Menu import](https://github.com/Penecruz/VAICOM-Community/blob/794416cd93082d0449b8592981a8dd01652312b0/VAICOM/Server/AuxMenu.cs#L186)
creates a command with the live mission action index; VAICOM sends
`mission.player.actionsequence`, whose Lua handler invokes
`missionCommands.doAction`. The mission must supply and permit the action.
Kiki does not implement that dynamic menu-import/action path, so these carrier
requests remain blocked rather than guessing an index or substituting a radio
message. Incoming bolter/waveoff handling and automatic AIRBOSS callbacks are
also distinct from outgoing pilot report/acknowledgement commands.

Carrier takeoff and abort use ordinary ATC messages, as in DCS's legacy ship
departure menu; actual availability depends on the simulator's carrier mode.
The carrier-named launch intent is a compatibility alias for the existing
ground-crew launch command. Its phrase belongs to the GroundCrew speech class
so `chief request carrier launch` is available on ICS. Its routing requires ground
validation, and sends `insert=false` with `[true]`, as specified by the F-14
ground-crew menu. Requesting marshal instructions uses the carrier inbound
message. Phrase-to-packet regressions and existing catalog/adapter parity
checks live in the [command tests](../../crates/kiki-dcs/src/vaicom/intents.rs).

### State Chunks (Port 33492)

VAICOM broadcasts state in **11 chunks**, each with a `cid` (chunk ID):

| Chunk | Content |
|-------|---------|
| 1 | Client info, DCS version, theatre, mission options |
| 2 | Player state (callsign, aircraft, radios) |
| 3 | Mission briefing |
| 4 | Recipients: Player, Flight, JTAC, AWACS, Tanker, Crew, Aux, Cargo, Moose |
| 5-6 | Recipients: ATC |
| 7-8 | Recipients: Allies |
| 9 | Menu/cargo auxiliary data |
| 10 | F-14 RIO state plus player and camera position |
| 11 | Aircraft payload information |

**Note**: Chunk 12 is defined in VAICOM source but never sent by the live patched DCS loop—the
Lua send loop is `for i=1,11 do`. Rust mocks and harness emitters may still generate a reserved
chunk 12 heartbeat marker for testing.

Example Chunk 2 (player state):
```json
{
  "cid": 2,
  "client": "VAICOMPRO",
  "payload": {
    "playercallsign": "Colt11",
    "id": "F-14B",
    "radios": [
      {
        "displayName": "UHF ARC-159",
        "frequency": 242000000.0
      }
    ]
  }
}
```

The wire format is inconsistent about whether frequencies and some identity
fields arrive as strings or numbers. The adapter treats that normalization as a
code concern; use this doc for sequencing and examples rather than field-by-
field schema restatement.

Normalization rules that callers should expect:

- frequencies arrive on the wire in Hz and are normalized to MHz inside Kiki
- command admission and execution check both the recipient's primary and alternate
  frequencies against the radios at rounded integer-kHz precision, matching
  WorldModel validation; sub-kHz export noise does not reject the same channel
- fields such as `id`, `sortie`, and related identity values may arrive as
  strings or numbers
- payload shapes use aliases such as `displayName` versus `name` and
  `frequency` versus `freq`
- all state chunks are wrapped under a `payload` field
- Kiki identifies itself as `KIKI` in command packets
- chunk 10's `riostate` payload is aircraft-specific and only meaningful when
  the active aircraft exposes Tomcat RIO state

### Radio Events (Port 44111)

The panel sends a UDP event on `onMsgStart`. It handles `onMsgFinish` locally.

```json
{
  "domsg": true,
  "pMsgSender": { "id_": 16777472 },
  "pMsgReceiver": { "id_": 16778240 },
  "eventid": 1,
  "eventkey": "wMsgLeaderInbound",
  "text": "Colt 1-1, Batumi, Fly heading 270, QFE 29.92, Runway 13",
  "parameters": { "speed": 250, "altitude": 2000 },
  "speech": { "id": "V_ATC_BATUMI" },
  "fsm": "Tuned"
}
```

## Producer Bridge Transition

The [producer schema](../../contracts/dcs-producer.schema.json) owns the role
handshake, capture envelope and ordered owner-control shapes. Export serves
separate Core/panel sockets on loopback. Core sends a fresh UUID challenge on
each connection and validates its echoed welcome/snapshot; panel welcomes have
a null owner snapshot. Missing nullable fields and unknown wire fields are
rejected. A gapped owner-control sequence or owner loss withdraws local authority.

An observed `LuaExportStart` establishes a session. The first Core UUID can seed
ordinary owner-local session/registration IDs; reconnect preserves the surviving
session, while observed stop/start changes it. A duplicate active start is
idempotent. Unexpected replacement is unknown until supported start evidence.
No simulator RNG or persistent panel-counter custody is required. A well-formed
peer without usable observed binding receives an unknown/null welcome.

The panel opens `kiki_panel_radio` and `kiki_panel_state` producer streams.
Registrations are captured by callbacks/collections, never read from a newest-
token global at Core ingress. State captures carry an observed player token and
reserve a frame identity before collection. Radio uses null player association
and survives seat-only cockpit invalidation. Actual producer teardown/socket
loss revokes that source; recovery uses a fresh registration in the same session.

The optional envelope field `game_time` carries `elapsed_s` from the DCS model
clock and, when sampled successfully in the same capture, `mission_start_s`.
Both values accept finite nonnegative seconds including zero. Export samples
time during telemetry collection, the panel shares one sample across all 11
state chunks, and the radio callback samples when the transmission starts.
Reference collections sample their own time. A failed elapsed-time read or an
older producer leaves the field absent. DCS-BIOS has no game-time source.

Versioned captures travel panel → Export → Core on the existing TCP bridge.
Export queues issuance/revocation before their data on the same Core connection,
so UDP/control arrival races cannot create authority. Only exact issued session,
registration, producer, stream and player tuples are admitted. Raw legacy UDP
remains unassociated. Protocol-marked UDP is rejected by those legacy parsers.

On TCP 44100, Export waits for a role-tagged `PeerHello` before sending a
welcome. Only a Core peer receives registered `kiki_export` state captures
during an active epoch. Core rejects the retired `type: hello` and
`type: telemetry` frames. Update the installed Export script together with Core.

The associated state producer preserves valid UTF-8 text byte-for-byte. DCS's
native JSON codec can pass malformed string bytes through unchanged; each such
byte is replaced with U+FFFD only in the associated state JSON before applying
the existing wire/queue bounds. This avoids losing an entire recipient-bearing
frame without guessing a native code page. The original malformed display glyph
cannot be recovered by this conversion. Numeric recipient identities and the
original native table/legacy UDP bytes are unchanged. Incoming malformed UTF-8
still fails Export/Core validation; this conversion grants no admission authority.

`ProducerSession` uses a 1,024-sequence window per issued registration. Reordering
is accepted once; duplicates/too-old values are rejected and gaps remain explicit.

An associated Export state can include `seat_index` from the current guarded
`LoGetPlayerSeat` observation. Zero is a real index. An absent field provides
no seat evidence. The opaque player epoch only fences captures.

An associated panel frame can include `roster_count` in chunk 8. Count all
recipients before splitting categories across chunks 4 through 8 and before
applying their limits. Core requires all five recipient maps, the same count
after assembly and the same count after conversion to domain identities.
If a provider cannot enumerate its list, the panel withholds the count.
Any mismatch or absent count leaves coverage unknown. Legacy UDP omits this
field and retains its existing presence checks.

Eleven state chunks join only within identical registration/session/stream/player/
frame identity and consistent capture sequence. Old/incomplete/mixed frames cannot
complete a newer collection. Standalone fixed-reference publications use their
[strict source-owned payload](../../contracts/dcs-producer.schema.json#/definitions/reference_publication)
and typed codec. They require a current issued player registration and reject
older committed per-source snapshots; an independent source cannot erase another
source family. The [Core–Rio owner](core-rio.md#fixed-references-and-relative-geometry)
defines subsequent reference revisions, source withdrawal and geometry.

The panel publishes own-coalition mission bullseye and static terrain airfield
reference points on its existing player-bound state registration, at most once
per two seconds per source. Coordinates use the source's actual DCS converter;
unknown altitude is explicitly null. Invalid coordinates are omitted, source
failure is unavailable, and permission loss revokes cockpit publication. Terrain
scanning and escaped publication bytes are bounded; omitted rows remain counted
(a bounded scan explicitly qualifies its count as a lower bound). The exporter
publishes `ownship_route` as unavailable: native F-14 samples did not supply the
expected route table, and cockpit labels/edit synchronization are unqualified.
It never invents WAY PT/FIX PT/IP/HB from raw indices or mission files. See the
[source qualification limits](../knowledge/dcs-lua-api.md#fixed-navigation-source-qualification).

`DcsEvent::Producer` exposes validated snapshots, controls, lifecycle, captures
and coverage/loss events to downstream consumers. It cannot be injected as a
legacy JSON event. The mission reducer and radio ledger own subsequent Core
mission IDs, conversation/history publication, source-health and final action
guards; the bridge does not silently turn compatibility data into that context.

Each newline-delimited frame is at most 65,536 UTF-8 wire bytes, including newline.
Queues retain at most 256 KiB of unsent bytes per peer and exact partial offsets.
Coalesced reads/writes preserve individual frame bounds. At most 66 sockets and
64 active registrations are retained. Export and panel perform bounded nonblocking
I/O per frame; observed stop makes one bounded best-effort end-message drain,
then closes peers. Slow/full/invalid peers and consumer backpressure close the
connection. Missing end delivery still withdraws admission through owner loss.

Association means capture under Kiki's observed lifecycle. Opaque native queued
work may lack original occurrence/seat evidence. Keep that limitation and unknown
audience explicit; do not claim hearing, acknowledgement or current clearance.
Perfect native queue attribution is not an acceptance prerequisite. See the
[manual recording procedure](../tools/vaicom-live-test.md#producer-association-recording).

## Verification Commands

Check if ports are in use:
```powershell
Get-NetUDPEndpoint -LocalPort 33491,33492,44111 | Select-Object LocalAddress, LocalPort, OwningProcess
```

Check if scripts are patched:
```powershell
Select-String -Path "C:\Program Files\Eagle Dynamics\DCS World OpenBeta\Scripts\UI\RadioCommandDialogPanel\RadioCommandDialogsPanel.lua" -Pattern "vaicom"
```

## Related Docs

- [VAICOM Adapter](../../crates/kiki-dcs/src/vaicom/README.md)
- [VAICOM Comms Model](../arch/vaicom-comms-model.md)
- [VAICOM Live Test](../tools/vaicom-live-test.md)
- [dcs-patcher CLI](../tools/dcs-patcher-cli.md)

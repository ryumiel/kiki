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
| 33492 | **VAICOM Pro App** | **Kiki runtime** |
| 33334 | DCS (RadioCommandDialogsPanel) | DCS (patched scripts) |
| 44111 | **VAICOM Pro App** | **Kiki runtime** |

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

When Kiki replaces the VAICOM Pro App, the flow simplifies:

```
┌──────────────────┐                                     ┌─────────────────┐
│   Kiki runtime   │         UDP Direct                  │      DCS        │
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

Radio message events emitted by `RadioCommandDialogsPanel.lua`. There are two payload types:

**Full Payload (`onMsgStart`):**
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

**Sparse Payload (`onMsgFinish`):**
```json
{
  "domsg": false,
  "fsm": "idle"
}
```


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

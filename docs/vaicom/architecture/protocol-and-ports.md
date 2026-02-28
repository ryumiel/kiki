# VAICOM Protocol & Port Architecture

## Port Overview

| Port | Protocol | Direction | Purpose |
|------|----------|-----------|---------|
| 33491 | UDP | Client → DCS | Commands (aicomms, RequestUpdate) |
| 33492 | UDP | DCS → Client | State broadcast (chunks 1-11; chunk 12 reserved) |
| 44111 | UDP | DCS → Client | Radio events |

## Port Ownership

| Port | Owner When VAICOM App Running | Owner When Using naval-aviation-core |
|------|-------------------------------|--------------------------------------|
| 33491 | DCS (via Export.lua forward) | DCS (via Export.lua) |
| 33492 | **VAICOM Pro App** | **naval-aviation-core** |
| 33334 | DCS (RadioCommandDialogsPanel) | DCS (patched scripts) |
| 44111 | **VAICOM Pro App** | **naval-aviation-core** |

## Communication Flow

```
┌──────────────────┐         ┌─────────────────┐         ┌─────────────────┐
│  Client (Jarvis) │         │  VAICOM Pro App │         │      DCS        │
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

When naval-aviation-core replaces VAICOM Pro App, the flow simplifies:

```
┌──────────────────┐                                     ┌─────────────────┐
│  naval-aviation  │         UDP Direct                  │      DCS        │
│      -core       │◄───────────────────────────────────►│  (Patched Lua)  │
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
| `aicomms.request` | Execute comm intent (e.g., tanker request) |

Example RequestUpdate:
```json
{
  "type": "mission.player.requestupdate",
  "client": "jarvis"
}
```

### State Chunks (Port 33492)

VAICOM broadcasts state in **11 chunks**, each with a `cid` (chunk ID):

| Chunk | Content |
|-------|---------|
| 1 | Mission basics (theatre, time, country) |
| 2 | Player state (callsign, aircraft, radios) |
| 3 | Mission briefing |
| 4 | Recipients: Tanker, AWACS, Flight, JTAC |
| 5-6 | Recipients: ATC |
| 7-8 | Recipients: Allies |
| 9 | Menu/cargo auxiliary data |
| 10 | Player position |
| 11 | RIO state (F-14 only) |

**Note**: Chunk 12 is defined in VAICOM source but never sent—the Lua loop is `for i=1,11 do`.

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
  "fsm": "Idle"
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

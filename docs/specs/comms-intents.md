# v0.4 — Comms Intent Spec Sheets (Complete Set) + Checklist Specs (Complete Set)

> **Draft / evolving spec**: These sheets are intended to seed implementation and AI-agent workflows.
> They are **not final** and may change as DCS module constraints, available telemetry, and UX learnings become clearer.

---

## 0) Shared conventions

### Styles

* **NATOPS-ish**: more complete/formal, “real-world flavored”
* **DCS-practical**: shorter, optimized for DCS comm-menu reality

### Slot types

* **Required**: must be present to execute automation (or must be inferable)
* **Recommended**: improves clarity/realism; missing reduces score
* **Optional**: not required; minor scoring impact

### Standard blocked reasons

* `RADIO_NOT_SELECTED`
* `FREQ_MISMATCH`
* `RECIPIENT_NOT_AVAILABLE`
* `LOW_CONFIDENCE`
* `COOLDOWN_ACTIVE`
* `KILL_SWITCH_ENABLED`
* `INTENT_NOT_ALLOWLISTED`
* `NOT_IMPLEMENTED`

### Automation policy (default)

* Execute only if:

  * `intent_confidence >= threshold_execute`
  * prerequisites pass
  * kill switch off
  * cooldown not active
  * optional “confirm-before-execute” is satisfied (config)
* Otherwise show **COMMS_CARD** with **Blocked reason** and “what to fix”.

### VR overlay channels used

* **SUBTITLE**: brief spoken confirmation + text
* **COMMS_CARD**: recipient + intent + suggested/corrected line + status (Executed/Blocked)

---

### ATC Intent Reference (Implemented)

The following ATC intents are implemented in `src/core/comms/intents.rs` and mapped to VAICOM wmsg_ids. Detailed spec sheets will be added as voice integration progresses.

#### Airfield ATC

| Intent ID | DCS ID | wmsg_id | Description |
|-----------|--------|---------|-------------|
| `COMMS.ATC_ENGINE_START` | `wMsgLeaderRequestEnginesLaunch` | 4099 | Request engine start clearance |
| `COMMS.ATC_TAXI_TO_RUNWAY` | `wMsgLeaderRequestTaxiToRunway` | 4101 | Request taxi to active runway |
| `COMMS.ATC_TAKEOFF` | `wMsgLeaderRequestTakeOff` | 4102 | Request takeoff clearance |
| `COMMS.ATC_ABORT_TAKEOFF` | `wMsgLeaderAbortTakeoff` | 4103 | Abort takeoff |
| `COMMS.ATC_AZIMUTH` | `wMsgLeaderRequestAzimuth` | 4104 | Request azimuth/heading |
| `COMMS.ATC_INBOUND` | `wMsgLeaderInbound` | 4105 | Report inbound to airfield |
| `COMMS.ATC_ABORT_INBOUND` | `wMsgLeaderAbortInbound` | 4106 | Abort inbound approach |
| `COMMS.ATC_REQUEST_LANDING` | `wMsgLeaderRequestLanding` | 4107 | Request landing clearance |
| `COMMS.ATC_TAXI_FOR_TAKEOFF` | `wMsgLeaderRequestTaxiForTakeoff` | 4108 | Request taxi for takeoff |
| `COMMS.ATC_TAXI_TO_PARKING` | `wMsgLeaderRequestTaxiToParking` | 4109 | Request taxi to parking |
| `COMMS.ATC_TOWER_TAKEOFF` | `wMsgLeaderTowerRequestTakeOff` | 4110 | Tower takeoff request |
| `COMMS.ATC_INBOUND_STRAIGHT` | `wMsgLeaderInboundStraight` | 4111 | Inbound for straight-in approach |
| `COMMS.ATC_APPROACH_OVERHEAD` | `wMsgLeaderApproachOverhead` | 4112 | Request overhead approach |
| `COMMS.ATC_APPROACH_STRAIGHT` | `wMsgLeaderApproachStraight` | 4113 | Request straight-in approach |
| `COMMS.ATC_APPROACH_INSTRUMENT` | `wMsgLeaderApproachInstrument` | 4114 | Request instrument approach |

#### Carrier ATC

| Intent ID | DCS ID | wmsg_id | Description |
|-----------|--------|---------|-------------|
| `COMMS.CARRIER_INBOUND` | `wMsgLeaderInboundCarrier` | 4188 | Report inbound to carrier |
| `COMMS.CARRIER_CONFIRM_LANDING` | `wMsgLeaderConfirmLandingOnCarrier` | 4189 | Confirm landing on carrier |
| `COMMS.CARRIER_REQUEST_LAUNCH` | `wMsgLeaderRequestLaunchCarrier` | 4190 | Request catapult launch |
| `COMMS.CARRIER_REQUEST_INBOUND` | `wMsgLeaderRequestInboundCarrier` | 4191 | Request inbound clearance |
| `COMMS.CARRIER_DECLARE_EMERGENCY` | `wMsgLeaderDeclareEmergencyCarrier` | 4192 | Declare emergency |
| `COMMS.CARRIER_FUEL_STATE` | `wMsgLeaderFuelStateCarrier` | 4193 | Report fuel state |
| `COMMS.CARRIER_REQUEST_MARSHALL` | `wMsgLeaderRequestMarshallCarrier` | 4194 | Request marshall stack entry |
| `COMMS.CARRIER_MARSHALL_AT_ANGELS` | `wMsgLeaderMarshallAtAngelsCarrier` | 4195 | Marshall at specified angels |
| `COMMS.CARRIER_COMMENCING` | `wMsgLeaderCommencingCarrier` | 4196 | Commencing approach |
| `COMMS.CARRIER_PLATFORM` | `wMsgLeaderPlatformCarrier` | 4197 | Report at platform |
| `COMMS.BALL_CALL` | `wMsgLeaderHornetBall` | 4198 | Ball call (LSO) |
| `COMMS.CARRIER_CLARA_BALL` | `wMsgLeaderClaraBall` | 4199 | Clara/no ball call |
| `COMMS.CARRIER_WAVEOFF` | `wMsgLeaderWaveoffCarrier` | 4200 | Waveoff |
| `COMMS.CARRIER_BOLTER` | `wMsgLeaderBolterCarrier` | 4201 | Report bolter |
| `COMMS.CARRIER_TAXI_TO_CAT` | `wMsgLeaderRequestTaxiToCatCarrier` | 4202 | Request taxi to catapult |
| `COMMS.CARRIER_REQUEST_TAKEOFF` | `wMsgLeaderRequestTakeoffCarrier` | 4203 | Request takeoff |
| `COMMS.CARRIER_ABORT_TAKEOFF` | `wMsgLeaderAbortTakeoffCarrier` | 4204 | Abort takeoff |

> **Source**: All wmsg_ids from `third_party/VAICOM-Community/VAICOM/Database/DcsMessageTable.cs`

# Part A — Comms Intents

### Air-to-air / ATC intents (12)

You already have full spec sheets for:

* `COMMS.TANKER_REQUEST_REFUEL`
* `COMMS.BALL_CALL`
* `COMMS.MARSHAL_CHECKIN`

Below are the **remaining 9** in the same format.

### Ground crew intents (12)

Ground crew commands use VAICOM's `Crew` recipient category, `insert: false` (no communicator), and `messagetype: "mission.player.aicomms"`. All share `wmsg_id: 4174`.

| Intent ID | DCS ID | Parameter | Live Tested |
|-----------|--------|-----------|-------------|
| `COMMS.GROUND_POWER_ON` | `wMsgLeaderGroundToggleElecPower` | `[true]` | Yes |
| `COMMS.GROUND_POWER_OFF` | `wMsgLeaderGroundToggleElecPower` | `[false]` | Yes |
| `COMMS.GROUND_CHOCKS_PLACE` | `wMsgLeaderGroundToggleWheelChocks` | `[true]` | Yes |
| `COMMS.GROUND_CHOCKS_REMOVE` | `wMsgLeaderGroundToggleWheelChocks` | `[false]` | Yes |
| `COMMS.GROUND_CANOPY_OPEN` | `wMsgLeaderGroundToggleCanopy` | `[true]` | Yes |
| `COMMS.GROUND_CANOPY_CLOSE` | `wMsgLeaderGroundToggleCanopy` | `[false]` | Yes |
| `COMMS.GROUND_AIR_CONNECT` | `wMsgLeaderGroundToggleAir` | `[true]` | Yes |
| `COMMS.GROUND_AIR_DISCONNECT` | `wMsgLeaderGroundToggleAir` | `[false]` | Yes |
| `COMMS.GROUND_REPAIR` | `wMsgLeaderGroundRepair` | (none) | Yes |
| `COMMS.GROUND_REARM` | `wMsgLeaderRequestRearming` | (none) | Yes |
| `COMMS.GROUND_SALUTE` | `wMsgLeaderGroundGestureSalut` | `[true]` | No (needs test env) |
| `COMMS.GROUND_CAT_LAUNCH` | `wMsgLeaderGroundRequestLaunch` | `[true]` | No (needs carrier) |

**Key conventions** (confirmed by VAICOM C# source + live testing):
- `reccat: "Crew"` — NOT `"Ground"` (which crashes the Lua scripts)
- `insert: false` — Crew category has no recipients, so no communicator to insert
- Toggle commands use `parameters: [true]` for ON/place/open/connect, `[false]` for OFF/remove/close/disconnect

---

## 1) `COMMS.TANKER_READY_PRECONTACT`

### Purpose

Tell the tanker you are stabilized and ready to move from observation to precontact.

### Trigger phrases (examples)

* “Ready precontact”
* “Ready”
* “Cleared precontact?”
* “Texaco, Sniper 3, ready precontact”

### Slots

**Required**

* `tanker_callsign` (spoken or inferred from mission context)
* `own_callsign` (required for NATOPS-ish scoring; optional in DCS-practical)

**Recommended**

* `position` (“left/right observation”, “astern”)
* `stabilized` boolean implied by phrase (“ready precontact”)

**Optional**

* `fuel_state`

### Gold output templates

**NATOPS-ish**

* “{TANKER}, {OWN_CALLSIGN}, {POSITION}, ready precontact.”

**DCS-practical**

* “{TANKER}, {OWN_CALLSIGN}, ready precontact.”
* If callsign omitted: “{TANKER}, ready precontact.”

### Grading rubric (0–10)

* (3) Correct tanker recipient present/inferred
* (2) Clear “ready precontact”
* (2) Own callsign
* (2) Position cue
* (1) Brevity/clarity (no extra fluff)

### Automation prerequisites

* Tanker recipient available in comm menu
* Radio selected and (if available) tuned appropriately

### Automation action

* `dcs_comms.invoke(intent="READY_PRECONTACT", recipient=tanker_callsign)`

### VR overlay behavior

* COMMS_CARD always shown: “TEXACO — READY PRECONTACT”
* If phase seems not refuel-ish (optional): ask for confirm before executing.

---

## 2) `COMMS.TANKER_DISCONNECT`

### Purpose

Initiate disconnect/abort/refuel stop, or respond to a need to break away.

### Trigger phrases

* “Disconnect”
* “Abort refueling”
* “Breakaway” (may be high priority; treat as urgent)

### Slots

**Required**

* `tanker_callsign` (spoken or inferred)
* `command` ∈ {`disconnect`, `abort`, `breakaway`}

**Recommended**

* `reason` (optional explanation: “unstable”, “turbulence”, “system”)

**Optional**

* `own_callsign`

### Gold output templates

**NATOPS-ish**

* “{TANKER}, {OWN_CALLSIGN}, disconnecting.”
* “{TANKER}, {OWN_CALLSIGN}, aborting refuel.”

**DCS-practical**

* “Disconnect.” / “Abort.” (if voice-only realism; still show on COMMS_CARD)

### Grading rubric (0–10)

* (4) Correct command (disconnect/abort/breakaway)
* (3) Correct recipient present/inferred
* (2) Brevity and urgency (especially “breakaway”)
* (1) Reason (bonus)

### Automation prerequisites

* Tanker recipient available
* For “breakaway”: can bypass some gating (still require kill switch off)

### Automation action

* `dcs_comms.invoke(intent="DISCONNECT", recipient=tanker_callsign)`
* For breakaway: `dcs_comms.invoke(intent="BREAKAWAY", recipient=tanker_callsign)` if exists; else map to best available.

### VR overlay behavior

* WARNING subtitle if “breakaway”
* COMMS_CARD shows what was sent and any reason

---

## 3) `COMMS.AWACS_DECLARE`

### Purpose

Ask AWACS to declare a specific contact or general “declare” in BVR.

### Trigger phrases

* “(Overlord), declare”
* “Declare contact”
* “Bogey dope” (can map to declare-ish depending on your preference)

### Slots

**Required**

* `awacs_callsign` (spoken or inferred)
* `request_type` ∈ {`declare`, `bogey_dope`}

**Recommended**

* `target_reference`:

  * `bullseye` (bearing/range), or
  * `bearing/range from ownship`, or
  * “nearest” / “group ahead”
* `own_callsign` (for NATOPS-ish scoring)

**Optional**

* `altitude_filter` (“high/low”)
* `aspect` request (later)

### Gold output templates

**NATOPS-ish**

* “{AWACS}, {OWN_CALLSIGN}, declare {TARGET_REFERENCE}.”
* “{AWACS}, {OWN_CALLSIGN}, bogey dope.”

**DCS-practical**

* “{AWACS}, declare.”
* “{AWACS}, bogey dope.”

### Grading rubric (0–10)

* (3) Correct recipient present/inferred
* (3) Clear request (“declare”/“bogey dope”)
* (2) Target reference provided (if applicable)
* (2) Brevity / correct structure

### Automation prerequisites

* AWACS recipient available
* Radio selected/tuned if possible

### Automation action

* `dcs_comms.invoke(intent="DECLARE", recipient=awacs_callsign)`
* If “bogey dope”: `intent="BOGEY_DOPE"`

### VR overlay behavior

* COMMS_CARD includes suggested target reference prompt if missing:

  * “Declare *what*? Nearest group?” (optional clarification)
* If low confidence: ask to confirm before sending.

---

## 4) `COMMS.AWACS_PICTURE`

### Purpose

Request general air picture / situational overview from AWACS.

### Trigger phrases

* “Request picture”
* “Picture”
* “{AWACS}, picture”

### Slots

**Required**

* `awacs_callsign` (spoken or inferred)

**Recommended**

* `scope` ∈ {`full`, `azimuth_sector`, `nearest_threat`} (default full)
* `own_callsign` (NATOPS-ish)

**Optional**

* `altitude_filter`
* `friendlies` request (later)

### Gold output templates

**NATOPS-ish**

* “{AWACS}, {OWN_CALLSIGN}, request picture.”

**DCS-practical**

* “{AWACS}, picture.”

### Grading rubric (0–10)

* (4) Correct request keyword (“picture”)
* (3) Correct recipient
* (2) Brevity
* (1) Optional scope (bonus)

### Automation prerequisites

* AWACS available in comm menu
* Radio gating

### Automation action

* `dcs_comms.invoke(intent="PICTURE", recipient=awacs_callsign)`

### VR overlay behavior

* COMMS_CARD shows short corrected line
* Subtitle: “Picture request sent.” or blocked reason

---

## 5) `COMMS.ATC_INBOUND`

### Purpose

Tell carrier/ATC you are inbound for recovery and request instructions (carrier “inbound” / “request recovery”).

### Trigger phrases

* “Inbound”
* “Request recovery”
* “{Carrier}, {callsign}, inbound”

### Slots

**Required**

* `carrier_name` or `atc_unit_name` (spoken or inferred)
* `own_callsign`
* `request_type` ∈ {`inbound`, `request_recovery`}

**Recommended**

* `fuel_state` (often useful)
* `case` ∈ {`I`, `II`, `III`} if known
* `position` (“10 miles”, “see you at 10”, etc.) — optional realism

**Optional**

* `angels`

### Gold output templates

**NATOPS-ish**

* “{CARRIER}, {OWN_CALLSIGN}, inbound, state {FUEL_STATE}.”
* “{CARRIER}, {OWN_CALLSIGN}, request recovery, state {FUEL_STATE}.”

**DCS-practical**

* “{CARRIER}, {OWN_CALLSIGN}, inbound.”
* (Fuel optional; displayed as suggestion if omitted)

### Grading rubric (0–10)

* (3) Correct recipient
* (3) Clear intent (inbound / request recovery)
* (2) Own callsign
* (2) Fuel state included (or bonus if included)

### Automation prerequisites

* Carrier/ATC available in comm menu
* Radio gating (ship/tower freq)

### Automation action

* `dcs_comms.invoke(intent="INBOUND", recipient=carrier_name)` (or ATC unit)
* If multiple ATC recipients exist, pick best match by availability.

### VR overlay behavior

* COMMS_CARD: show corrected line and “Executed/Blocked”
* If missing recipient and not inferable: ask “Which unit—carrier or tower?”

---

## 6) `COMMS.CASE_I_INITIAL`

### Purpose

Make the CASE I “initial” call (typically at 3 NM, 800 ft, 350 kts, straight-in initial).

### Trigger phrases

* “Initial”
* “{Carrier}, {callsign}, initial”
* “See you at 10” (optional mapping)

### Slots

**Required**

* `carrier_name` (spoken or inferred)
* `own_callsign`
* `call_type` = `initial`

**Recommended**

* `side` (port/starboard initial) if you care
* `state` fuel (optional)

**Optional**

* `angels/altitude` (not typical; optional)

### Gold output templates

**NATOPS-ish**

* “{CARRIER}, {OWN_CALLSIGN}, initial.”

**DCS-practical**

* “{OWN_CALLSIGN}, initial.” (if already on correct freq; still show inferred carrier on card)

### Grading rubric (0–10)

* (4) Correct “initial” call and brevity
* (3) Correct recipient (spoken or inferred)
* (2) Own callsign
* (1) Timing hint (bonus): if phase/position implies appropriate moment (optional)

### Automation prerequisites

* Carrier/ATC available
* Radio gating
* Optional phase gating: if far from recovery, ask confirm

### Automation action

* `dcs_comms.invoke(intent="CASE_I_INITIAL", recipient=carrier_name)`

### VR overlay behavior

* COMMS_CARD: corrected line + status
* If missing callsign: suggest adding it (depending on style)

---

## 7) `COMMS.TOWER_TAKEOFF_REQUEST`

### Purpose

Request takeoff clearance or signal ready for departure at an airfield.

### Trigger phrases

* “Request takeoff”
* “Ready for departure”
* “{Tower}, {callsign}, request takeoff”

### Slots

**Required**

* `atc_unit_name` (Tower) spoken or inferred
* `own_callsign`
* `request_type` ∈ {`request_takeoff`, `ready_departure`}

**Recommended**

* `runway` (if known)
* `holding_short` boolean implied (“holding short”)

**Optional**

* `departure_direction`

### Gold output templates

**NATOPS-ish**

* “{TOWER}, {OWN_CALLSIGN}, holding short runway {RWY}, request takeoff.”

**DCS-practical**

* “{TOWER}, {OWN_CALLSIGN}, request takeoff.”

### Grading rubric (0–10)

* (3) Correct recipient
* (3) Clear request takeoff
* (2) Own callsign
* (2) Runway/holding short info (bonus)

### Automation prerequisites

* Tower/ATC recipient available
* Radio gating (VHF/UHF depending on mission)

### Automation action

* `dcs_comms.invoke(intent="REQUEST_TAKEOFF", recipient=atc_unit_name)`

### VR overlay behavior

* COMMS_CARD: show corrected line; if runway unknown, omit in practical mode

---

## 8) `COMMS.WINGMAN_REJOIN`

### Purpose

Command AI wingman to rejoin/form up.

### Trigger phrases

* “Rejoin”
* “Form up”
* “{Wingman}, rejoin” / “{Flight}, rejoin”

### Slots

**Required**

* `recipient` ∈ {`wingman`, `element`, `flight`} (default `wingman`)
* `command` = `rejoin`

**Recommended**

* `side` (“left/right”) or `position` (“route formation”)

**Optional**

* `altitude/speed` instruction

### Gold output templates

**NATOPS-ish**

* “{RECIPIENT}, rejoin.” / “{RECIPIENT}, rejoin left.”

**DCS-practical**

* “Two, rejoin.” / “Flight, rejoin.”

### Grading rubric (0–10)

* (4) Clear command “rejoin”
* (3) Correct recipient
* (2) Brevity
* (1) Optional position instruction

### Automation prerequisites

* Wingman comm menu available
* Radio selection may not matter (AI comm is internal), but still gate on recipient availability

### Automation action

* `dcs_comms.invoke(intent="WINGMAN_REJOIN", recipient="WINGMAN")` (or element/flight)

### VR overlay behavior

* COMMS_CARD shows the exact executed command
* Subtitle confirms: “Wingman rejoin.”

---

## 9) `COMMS.WINGMAN_ENGAGE_BANDITS`

### Purpose

Command wingman/element to engage.

### Trigger phrases

* “Engage bandits”
* “Engage my target”
* “Cover me” (can map to engage/cover depending on your mapping)

### Slots

**Required**

* `recipient` ∈ {`wingman`, `element`, `flight`}
* `command` ∈ {`engage_bandits`, `engage_my_target`, `cover_me`}

**Recommended**

* `target_reference` (e.g., “my target”, “nearest bandit”) — typically implicit in menu commands

**Optional**

* `weapons_free` nuance (later)

### Gold output templates

**NATOPS-ish**

* “{RECIPIENT}, engage bandits.” / “{RECIPIENT}, engage my target.”

**DCS-practical**

* “Two, engage bandits.” / “Two, cover me.”

### Grading rubric (0–10)

* (4) Clear engage/cover command
* (3) Correct recipient
* (2) Brevity
* (1) Target reference clarity

### Automation prerequisites

* Wingman comm menu available
* Optional safety gating: if low confidence, ask confirm (to avoid accidental “engage”)

### Automation action

* `dcs_comms.invoke(intent="WINGMAN_ENGAGE", recipient="WINGMAN", args={command})`

### VR overlay behavior

* COMMS_CARD shows “Executed” with command label
* If confirm-required: pin card until confirm/cancel

---

# Part B — Checklist Specs (4 total)

> Checklist specs are intentionally **DCS-practical** and designed to be customizable per user preference.
> Each checklist supports voice commands and VR widget display.

## Shared checklist behavior

### Checklist states

* `Inactive` → `Active` → `Completed` / `Aborted`
* Steps: each step has `Prompt`, `Verify`, optional `AutoCheck` (if telemetry supports it), and `Notes`.

### Voice commands (global)

* “Start {checklist}”
* “Next” / “Back”
* “Repeat”
* “Hold” (pause callouts)
* “Skip”
* “Abort checklist”
* “What’s next?”

### Overlay behavior

* When active: show **CHECKLIST widget** (title + current step + next step)
* On step changes: subtitle confirmation (“Landing checks: hook down.”)

### Failure handling

* If a step is “verified failed” (telemetry shows wrong config), display:

  * WARNING or CHECKLIST note, and keep step active until corrected or skipped.

---

## 1) `CHK.STARTUP` (F-14 oriented, simplified)

### Purpose

Guide a consistent startup flow, especially useful in VR.

### Start triggers

* Manual: “Start startup checklist”
* Optional auto-suggest: `weight_on_wheels = true` and `engine_rpm ~ 0` and user says “startup”

### End condition

* Engines running, basic avionics/radios set (as defined by your preferred scope)

### Step list (v0.4 baseline)

1. **Parking brake — SET**
2. **Battery / power — ON** *(if modeled/observable)*
3. **Oxygen — ON** *(optional)*
4. **Fuel pumps/boost — AS REQUIRED** *(optional)*
5. **Engine start (Right) — START / STABILIZE**
6. **Engine start (Left) — START / STABILIZE**
7. **Generators — ON**
8. **Avionics — ON / SET** *(radar optional depending on training vs mission)*
9. **Radios — PRESET / FREQ SET**
10. **INS / alignment — AS REQUIRED** *(optional; can be long)*
11. **Flight controls — CHECK** *(optional if you want it here)*
12. **Brief — COMPLETE** *(verbal reminder step)*

### Automation policy

* Checklist itself is local.
* Can optionally call System Mode actions (e.g., “toggle performance overlay on startup”) only if configured.

### VR overlay

* Checklist widget with short steps; avoid long explanations.

---

## 2) `CHK.TAKEOFF` (F-14 oriented, simplified)

### Purpose

Ensure takeoff config and a last-second cross-check.

### Start triggers

* Manual: “Takeoff checks”
* Optional: when taxi speed low + near runway (hard to detect reliably → keep manual in v0.4)

### End condition

* Airborne and stable (or after takeoff roll complete)

### Step list (v0.4 baseline)

1. **Trim — SET**
2. **Flaps / slats — SET (TAKEOFF)**
3. **Stabilator / controls — FREE & CORRECT**
4. **Instruments — CHECK**
5. **Radios — SET / TOWER**
6. **Lights — AS REQUIRED**
7. **Transponder / IFF — AS REQUIRED** *(optional)*
8. **Hook — UP** *(verify)*
9. **Canopy — CLOSED/LOCKED** *(optional)*
10. **Final: “Ready” — CONFIRM**

### Optional telemetry verification

* `flaps != up` expected
* `hook == up`
* `gear == down` before roll (obvious)

### VR overlay

* Keep it fast; each step should be ≤ 2 seconds to read.

---

## 3) `CHK.LANDING` (Carrier/airfield adaptable, DCS-practical)

### Purpose

Support consistent landing configuration and key reminders in VR.

### Start triggers

* Manual: “Landing checks”
* Optional suggest: phase becomes `Approach` OR user says “in the break”

### End condition

* Weight on wheels after landing OR bolter/waveoff resets to approach steps

### Step list (v0.4 baseline)

1. **Fuel state — CHECK (joker/bingo awareness)**
2. **Hook — DOWN** *(carrier)* / *(skip for field)*
3. **Gear — DOWN**
4. **Flaps — FULL**
5. **DLC — ARM / AS REQUIRED** *(carrier)*
6. **Speed / AOA — ON-SPEED (coach may assist)**
7. **Radios — LSO/TOWER SET**
8. **Final call — PREP (Ball / Inbound / Tower as applicable)**

### Branches

* **Carrier branch**: Hook + DLC emphasized; Ball call is a prompted comm item.
* **Airfield branch**: Hook/DLC steps are skipped or optional.

### Integration with coaching

* `COACH.APPROACH_ONSPEED` may provide periodic cues while this checklist is active.

### VR overlay

* Checklist widget stays visible in approach; comms card appears when ball call is prompted.

---

## 4) `CHK.REFUEL` (Tanker flow support)

### Purpose

Reduce workload during AAR: config reminders and comm prompts.

### Start triggers

* Manual: “Refuel checks”
* Optional suggest: user says “tanker” or intent `COMMS.TANKER_REQUEST_REFUEL`

### End condition

* Disconnect completed or user aborts

### Step list (v0.4 baseline)

1. **Radio — TANKER SET**
2. **Lights — AS REQUIRED** *(optional)*
3. **Master arm — AS REQUIRED (safe)** *(optional)*
4. **Probe/Door — AS REQUIRED** *(if modeled for your aircraft)*
5. **Stabilize — OBSERVATION**
6. **Ready precontact — CALL** *(links to comm intent)*
7. **Closure — CONTROL** *(short reminder)*
8. **Disconnect — PLAN** *(prompt disconnect phrase)*

### Automation links

* Can suggest or trigger:

  * `COMMS.TANKER_REQUEST_REFUEL`
  * `COMMS.TANKER_READY_PRECONTACT`
  * `COMMS.TANKER_DISCONNECT`

### VR overlay

* Checklist + short coaching lines; avoid spam while user is concentrating.

---

# Part C — Appendix: Minimal phase detection (starter draft)

> This is a **draft heuristic** to help gate coaching/checklists. Adjust based on what signals you can reliably observe.

### Phase candidates

* `Startup`, `Taxi`, `Takeoff`, `Enroute`, `Bfm`, `Refuel`, `Approach`, `Landing`, `Shutdown`

### Heuristics (minimum viable)

* **Startup**: `weight_on_wheels=true` and `ias < 5` and (engines not stable OR avionics coming online)
* **Taxi**: `weight_on_wheels=true` and `5 <= ias < 40`
* **Takeoff**: `weight_on_wheels=true` and `ias >= 40` and accelerating strongly (or after takeoff clearance action)
* **Enroute**: `weight_on_wheels=false` and not near refuel/approach/BFM criteria
* **Approach**: `weight_on_wheels=false` AND (gear down OR flaps not-up OR descending sustained)
* **Landing**: `weight_on_wheels=true` after approach, or touchdown detected
* **Refuel**: recent tanker comm intent + stable airspeed band + proximity cue if available (often you won’t have proximity → use “intent + user confirmation”)
* **BFM**: high G / rapid heading changes / sustained high AOA or combat-mode flags if available (heuristic, configurable)

### Practical gating rule

If phase detection confidence is low:

* prefer **suggest** rather than **auto-trigger**
* require confirm-before-execute for automation

---

# Part D — What’s next (if you want to keep going)

1. Turn these specs into **machine-readable definitions** (TOML/JSON) for:

   * intents (slots + templates + rubric)
   * checklists (step lists + conditions)
2. Define the **tool contract** between AI lane and Rust core:

   * tool calls, acks, blocked reason codes, and message envelopes
3. Create a **test harness**:

   * feed scripted Context Snapshots + transcripts → expect tool calls + overlay outputs


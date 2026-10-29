# F-14B cockpit reading evidence

The [interpretation workflow](dcs-bios-interpretation-workflow.md) explains how
to investigate additional controls or another aircraft. This document owns the
F-14B-specific findings, source bindings and limitations.

## Scope and source binding

The [reconstruction profile](../../contracts/aircraft/f-14/gauge-reconstruction.json)
records 580 candidate outputs (including standby trim, fuel-selector and master-test context) across all 21 instrument components in the
design-kit package at revision `c1780b6bfa01646a80a848ee77bc7e813934c8c1`, plus RIO fuel, clock, altimeter, BDHI, standby attitude, IAS/Mach, countermeasure and recording-time counters, pilot ammunition/gun lead, ACM turn/slip, panel mode/status indicators, and reviewed warning/status lamps.
The version-2 profile owns runtime mappings, exact output definitions, source
identity, applicability guards and consumer-facing qualifications. Its shared
qualification references resolve to the reasons published with readings. The
separate [evidence data](f14-gauge-evidence.json) owns investigation metadata,
validation narratives, empirical derivations and geometry provenance, joined to
the profile by stable channel/source IDs. It is used by provenance tests, not
loaded by the runtime. Its investigation context records provenance rather than
defining a second set of runtime interpolation or freshness rules. Source
identity remains in the runtime profile because it
is also published with gauge snapshots. No measured calibration anchors were
supplied by the reference package or invented during this investigation.

The inspected installation is DCS `2.9.30.28738`, with the F-14 module installed
and DCS-BIOS `0.0.0+85e3ba6.kiki` loaded from the active Saved Games `DCS/Scripts` exporter.
`Export.lua` also loads Tacview, SRS, VAICOM, KikiExport, and haptic integrations;
none were changed. The module entry uses the DCS version, rather than a separate
F-14 version number. Kiki's runtime resolves the active catalog via its Saved
Games settings; the older gauge CLI prefers the bundled catalog.

The active exporter is upstream commit `85e3ba6b2e58fb9b1f7b1234b3e937db6ad47564`
with the three local fixes described below. The profile was rebound on 2026-10-29
to its installed module, helper and generated catalog. Existing indication curves
retain their arguments, domains and output allocations. Earlier captures came
from DCS-BIOS 0.11.2; replay proves decoder compatibility for unchanged channels,
not live behavior of the new exporter or newly corrected channels.

The runtime source guard pins normalized-text fingerprints independently of the
moving submodule. These are accidental-drift checks, not cryptographic security
checks. The capture manifest records actual file SHA-256 values. A changed required source, catalog output definition, aircraft version, or
aircraft identity cannot inherit an accepted conversion. Optional rounded
getter outputs are diagnostic: their absence or incompatible catalog definition
does not suppress a complete, independently guarded drum composite. The guarded API additionally checks the inspected
draw-argument file, BINGO bindings and the model/artwork assets recorded in the
profile. Binary asset fingerprints use the original bytes; text fingerprints
normalize CRLF. Each channel declares its required instrument sources. A missing
or changed instrument asset withholds only dependent readings, including any
composite that consumes an affected input. Shared exporter, aircraft version and
draw-binding failures still withhold all readings. `aircraft_matches` reports
shared aircraft identity; individual output status/reason reports instrument
asset applicability. Observed source diagnostics retain missing-file failures.
These checks assume the inspected default F-14B artwork, not arbitrary
custom cockpit liveries.

## Established findings

- `defineFloat` yields an export fraction. Signed VSI and accelerometer limits
  require `low + fraction * (high - low)` to recover a draw argument. That result
  is still not feet/minute or G. Endpoint snapping and integer quantization limit
  inversion accuracy.
- Installed `draw_args.lua` identifies argument 2125 as the IAS bug and 2126 as
  the Mach bug. Neither is current airspeed. The controller for the coupled
  IAS/Mach instrument is compiled, and accessible Lua supplies no calibration
  table or hidden-scale transition curve.
- Brake sources independently read PARK9260 and AUX9261. The original face
  supports colored pressure bands; exact PSI conversion remains unavailable.
- Upstream pilot fuel bindings use 6510–6517 and total ten-thousands uses 6027.
  Visually fixed low digits are constant-zero getters, not normalized arguments.
  Carry-aware fuel display estimates and selector context are implemented; exact mechanical carry timing remains unidentified.
- `PLT_FUEL_BINGO_DISP` rounds arguments 6022/6021/6020 and multiplies by 100
  pounds. Independent digit rounding can misread a carry; raw getter values are
  preserved separately from the reconstructed display. The two low digits are
  fixed zero. BINGO remains a selected threshold, separate from measured fuel.
- `PLT_COMP_DIAL` reads argument 1026, the AHRS latitude correction dial, also
  exported as `PLT_AHRS_LAT_DIAL`. It is not the BDHI heading card.
- EIG exports retain literal `TIT` identifiers. F-14B display semantics and
  conversion require aircraft-specific evidence; passive EGT artwork cannot
  certify the old TIT LUT or an engine telemetry substitution.

## Instrument coverage

The guarded `GaugeReconstructor` API supports 113 numerical readings
and 400 categorical channels, subject to each reading's domain and dependencies. It preserves raw outputs and reports qualifications in each
record's status/reason. Runtime ingestion publishes the same records through `ContextSnapshotV2.gauges`
and the HTTP/SSE world model. Readings remain separate from the legacy flat map
and physical Lua telemetry. Reviewed prototypes
with unresolved dependencies are not silently promoted.

| Component | Reading readiness | Remaining evidence |
|---|---|---|
| Oil pressure | Separate left/right 0–100 PSI tables implemented | Source/model estimates; no independent failure flag established |
| Exhaust nozzle position | Separate F-14B 0–100 percent tables implemented | Default-B artwork required; limited renderer checks do not establish full-range accuracy |
| Hydraulic pressure | COMB/FLT implemented | Independent categorical pump/pressure flags implemented |
| Accelerometer | Three piecewise g indications implemented | Retained roles inferred from one session; reset dynamics unverified |
| Clock | Four cyclic hand readings implemented | Timer button is not elapsed time/running state; timer export binding corrected |
| Vertical velocity | Registered nonlinear ft/min curve implemented | Printed-mark precision, no live sensor accuracy claim |
| Radar altimeter | Separate altitude/threshold curves implemented | Altitude requires OFF/test hidden; raw-zero alias and unnumbered arc unavailable |
| Servopneumatic altimeter | Fine pointer modulo 1,000 ft implemented | Pressure/thousands carries checked live; ten-thousands carry uses an explicitly transferred display convention |
| Airspeed/Mach | Coupled IAS/Mach implemented | 200–210 interval is an interpolated estimate with adjacent-mark bracket; no exact subtick claim |
| BDHI | Heading and two displayed bearings implemented | Fractional distance and qualified coarse-carry estimates implemented; range OFF and off-center coarse drums at the fine wrap still gate readings |
| Standby attitude | Roll, base pitch and qualified source-axis trim correction implemented | Missing roll/trim retains base pitch; full perspective-correct visual compensation is not claimed |
| Electronic instrument group | Empirical estimate | Six active RPM/EGT/FF mappings use a frozen raw-to-height fit and source scale; estimates outside captured ranges are explicitly extrapolated |
| Fuel quantity | Two tapes and carry-aware BINGO/selected/total counters implemented | BINGO getter carry error reproduced live; quantity carries use a transferred convention; EXT/FEED/WING group context retained |
| AOA indicator | 0–30 units implemented with OFF gate | Units are not geometric degrees; indexer lamp states are separate categories |
| Wing sweep | Actual/command/minimum 20–68 degrees implemented with OFF gate | Oversweep not measurable from this tape; independent mode labels exposed categorically |
| Liquid oxygen quantity | Source/model indicated liters implemented | OFF must be hidden; test-control context does not establish usable remaining quantity |
| Cabin pressure | Source/model scale implemented | Pressure altitude in feet, not PSI |
| Brake pressure | Independent PARK/AUX band categories implemented | Indeterminate boundaries retained; bands do not establish continuous PSI |
| Standby compass | Qualified heading and tilted fixed-index correction implemented | Neutral tilt retains phase heading; tilted readings require roll and a visible reference-row intersection |
| Control surface position | Four source/model printed scales implemented | Up-positive tails and right-positive rudders; scale units are not established actuator degrees |
| Wheels/flaps position | Reviewed endpoint glyph categories implemented | Intermediate/OFF combinations and lossy boolean aliases retain qualification |

### Final coverage disposition

The installed catalog's 140 pilot Gauges and 49 RIO Gauges entries are all
represented in the profile. This audit found no additional numerical analogue
gauge requiring promotion. Reviewed warning/status lamps add 161 literal lamp
readings; 159 are new profile rows and two replace raw-only radar-altimeter
warning/test entries.

The 67 remaining raw-only rows have explicit roles: 51 constituent or constant-zero
drums, 12 aliases, the standby trim geometry input, two compass geometry
inputs and the clock timer button. Constituent drums support the published composite readings rather
than independent numbers. Compass geometry inputs support heading reconstruction;
they are not aircraft pitch/bank telemetry. The timer button is control animation,
not elapsed time or a timer-running flag.

Other unprofiled float exports are configuration/control positions, including
lighting, throttle and canopy controls, rather than overlooked analogue
instrument readings. This coverage claim excludes ALR-67/threat interpretation,
unreviewed cockpit controls and F-14A-specific mappings. A separate bounded control audit adds the 169 categorical control positions, three selected channel numbers, two displayed preset numbers and 26 selected-setting/digit readings below.

### Checklist and configuration controls

A source audit adds 169 categorical control positions, three selected channel numbers, two displayed preset numbers and 26 selected-setting/digit readings. Each uses an explicit
reviewed enum table and the exact installed packed output definition. Exporter,
aircraft, catalog and receipt checks remain required; instrument artwork does
not gate ordinary source-defined positions. The thirteen controls whose label order or draw domain
was resolved using model geometry additionally require the inspected
F-14B model fingerprint. Invalid enum codes remain unavailable.
Legacy decoded control integers and booleans are preserved for existing consumers;
the guarded category is the source-qualified interpretation.

| Family | Promoted controls |
|---|---|
| Electrical and hydraulics | Left/right and emergency generators; hydraulic transfer, isolation and emergency flight-control pump selectors; three associated covers |
| Engines | Left/right inlet ramps, throttle mode/temperature, anti-ice, airstart, crank, left/right PRI/SEC, asymmetric thrust limiter and cover |
| Fuel | Feed and cover, wing/external transfer, refueling probe, dump |
| Landing configuration | Gear and hook handles, hook bypass, nose-strut selector, anti-skid selector, parking-brake handle, spoiler overrides and covers |
| Flight control | Pitch/roll/yaw SAS, autopilot vector/carrier, altitude, heading and engage selectors |
| Crew and weapons | Pilot/RIO oxygen and seat-arming levers, RIO ejection command, emergency wing-sweep cover/pop-out; master arm and cover |
| Environment | Five air-source display buttons, cabin-pressure dump, temperature AUTO/MAN, windshield air, taxi-light switch |
| Display and approach | HUD/VDI/HSD power and modes, individual HUD mode and navigation-steering selected indicators |
| Exterior lights | Wing/tail DIM/OFF/BRT, steady/flash, anti-collision power selection |
| Mission configuration | ACM cover, TCS acquisition/FOV/slave selectors, eight weapon-panel configuration-indication lamps |
| IFF and datalink | IFF master/code, mode enables and test/IDENT selectors; datalink power/antenna/reply/CAINS/antijam, beacon power/mode |
| Instrument and mission modes | Pilot/RIO altimeter selectors, RWR power/display modifier, DECM mode, countermeasure power/dispense/flare modes, radar liquid cooling |
| Communications and navigation | Pilot UHF frequency/function modes, RIO V/UHF frequency/function modes, pilot/RIO TACAN modes, X/Y and NORMAL/INVERSE, RIO navigation and destination selectors, AN/ARA-63 power/channel and pilot/RIO TACAN selected numbers, radio squelch and RIO AM/FM |

These describe selected positions, not actual system operation or checklist
completion. For example, gear DOWN does not prove downlock, generator NORM does
not prove power supply, and autopilot ENGAGE does not prove a coupled mode is
active. Navigation alignment selection does not prove alignment completion.
Master arm is subject to interlocks; ARC-159 ADF is documented as nonfunctional.
Parking-brake raw 0 means PULLED/APPLY and raw 1 means STOWED/RELEASE, not a generic
OFF/ON polarity. Cover readings report their own positions, independently of the controls beneath them.

Evidence is the installed `F-14.lua` helper definitions, DCS keyboard command
labels and clickable draw domains, checked against the Heatblur cockpit manual.
Exact raw-to-category labels reside in
[controls.rs](../../crates/kiki-dcs/src/dcs_bios/reconstruction/controls.rs);
[the profile](../../contracts/aircraft/f-14/gauge-reconstruction.json) records
bindings and per-channel interpretation. The audit inventory includes all 1,261
installed catalog entries; this is a bounded priority pass, not a claim that all
cockpit controls are interpreted.

The follow-up source/model review resolves the previously conflicting switches:

| Export | Raw 0 | Raw 1 | Evidence |
|---|---|---|---|
| `PLT_EMERG_GEN_SW` | NORM | OFF/RESET | Model argument 926 compared with adjacent generator lever poses and labelled manual photo; BIOS metadata is reversed |
| `PLT_TACAN_MODE_NORMAL_INV` | NORMAL | INVERSE | Pilot argument 2042 lower/upper poses and manual panel labels |
| `RIO_TACAN_MODE_NORMAL_INV` | NORMAL | INVERSE | RIO argument 373 lower/upper poses and manual panel labels |
| `PLT_TACAN_CHANNEL`, `RIO_TACAN_CHANNEL` | X | Y | Helper domains, model lever poses and X/Y panel labels agree |

Pilot TACAN uses the special helper range -1..2, while the actual switch poses
are -1/+1; these decode to enum 0/1. RIO uses 0/1 directly. Keyboard action
names are not interchangeable with draw-state labels: the NORMAL/INVERSE
metadata is consistent with model geometry despite conflicting action names.
The manual describes INVERSE as nonfunctional, so its selected state does not
establish functioning inverse TACAN. No exporter change was needed for these
read-only interpretations.

Each air-source output reports `selected_NO` or `selected_YES` for that latched
display button. The manual describes RAM, OFF, L, R and BOTH as mutually exclusive,
but the readings preserve each received bit independently. Missing or conflicting
receipts do not become a fabricated combined selection. In particular, all-zero
bits do not imply OFF. The old composite string defaults to OFF without checking
the OFF button and remains outside the interpreted profile. Selection does not
prove bleed-air supply, pressurization or air-conditioning operation.

The landing, crew-safety and environment review adds these 15 controls. Labels
are decoded selected/indicated positions; exporter enum rounding does not certify
an exact settled mechanical endpoint.

| Control | Decoded states, starting at raw 0 |
|---|---|
| Hook bypass | CARRIER, FIELD |
| Nose strut | KNEEL, OFF, EXTD |
| Inboard/outboard spoiler override | NORM, ORIDE |
| Inboard/outboard spoiler covers | CLOSED, OPEN |
| Pilot/RIO seat-arming levers | OFF, ARMED |
| RIO ejection command | MCO/AFT, PILOT/FWD |
| Emergency wing-sweep cover | CLOSED, OPEN |
| Emergency wing-sweep pop-out | STOWED, EXTENDED |
| Cabin pressure | NORM, DUMP |
| Temperature mode | AUTO, MAN |
| Windshield air | OFF, AIR, RAIN REPEL |
| Taxi-light switch | OFF, ON |

The seat labels preserve the installed input names OFF/ARMED for arguments
404/498. They do not certify actual seat safety or firing capability. The separate
`PLT_EJECT_SEAT_SAVE`/`RIO_EJECT_SEAT_SAVE` float exports use arguments 2503/2504
and have not inherited these mappings. RIO command labels use the manual's
AFT=MCO and FWD=PILOT definitions; this reports sequencing selection, not an
ejection event. No live crew-safety controls were operated for verification.

Nose-strut OFF is the spring-loaded center; KNEEL/EXTD does not prove strut or
launch-bar position. Hook bypass selects AoA indication logic, not hook position.
Spoiler ORIDE selects symmetry-protection override; it does not prove spoiler
movement or completion of the associated MASTER RESET action. These bindings
are checked for F-14B, not the different F-14BU cockpit. Wing-sweep pop-out is
separate from cover position and wing angle. Environment and taxi-light switches
report selections, not actual pressure, temperature, airflow or illumination.

The navigation/mission pass adds 14 categorical states and three numerical
selected-channel readings:

| Control | Mapping |
|---|---|
| Pilot/RIO altimeter selector | 0 STDBY, 1 NORM/NEUTRAL, 2 RESET |
| AN/ARA-63 power | 0 OFF, 1 ON |
| AN/ARA-63 selected channel | Raw 0–19 becomes channel 1–20 |
| Pilot/RIO TACAN selected number | `10 * outer + inner`, using decoded outer 0–12 and inner 0–9 |
| RWR power | 0 OFF, 1 ON |
| RWR display modifier | 0 LMT, 1 OFF (neutral), 2 OFST |
| DECM mode | 0 OFF, 1 TEST STBY, 2 TEST HOLD 3 SEC, 3 TEST ACT, 4 REC, 5 RPT |
| Countermeasure power | 0 OFF, 1 MAN, 2 AUTO CHAFF/MAN |
| Chaff/flare/jammer dispense controls | 0 SGL, 1 STBY, 2 PRGM |
| Flare mode | 0 PILOT, 1 NORM, 2 MULTI |
| Radar liquid cooling | 0 AWG-9, 1 OFF, 2 AWG-9/AIM-54 |

Selected TACAN numbers publish on the existing pilot/RIO `TACAN_DIAL_TENS`
records with units `channel`; their raw fields still contain the outer selector.
The paired `TACAN_DIAL_ONES` records retain the selected digit categories. Both
receipts must be fresh and source-compatible, but latest receipts do not prove
an atomic simulator frame. These are discrete selector indices, not animated
drums, so no carry or digit-center rules apply. All 000–129 combinations remain
literal selected numbers; an operational channel or reception is not inferred.
X/Y, command ownership and power are separate. AN/ARA-63 selection likewise
does not require power or reception to describe the knob setting.

Altimeter RESET is spring-loaded; the manual requires a hold of about three
seconds with CADC power/data. NORM/NEUTRAL does not prove servo operation, and
RESET does not prove the hold completed. Existing STBY flags remain separate.
RWR mode OFF is the spring-centered display modifier, not receiver power OFF.
Countermeasure SGL/PRGM positions spring back to STBY and do not prove dispensing
or program completion. DECM test positions do not certify a three-second hold
or successful BIT. Liquid cooling does not prove flow, radar readiness or missile
preparation. Installed F-14B sources identify AN/ALE-39 and AN/ALQ-126, despite
older ALE-37/ALQ-100 descriptions in BIOS; literal export identifiers are retained.

The display/lighting/IFF/datalink review adds 40 categorical outputs:

| Group | Decoded states, starting at raw 0 |
|---|---|
| HUD/VDI/HSD power, HUD declutter, anti-collision | OFF, ON |
| HSD display mode; ECM override | ECM/TID/NAV; OFF/ORIDE |
| VDI display mode; VDI landing and HUD AWL | NORM/TV; ACL/ILS |
| Five HUD mode and five navigation-steering buttons | NO, YES for each rotating selected indicator |
| Wing/tail position lights; flash | DIM/OFF/BRT; STEADY/FLASH |
| IFF audio/light | LIGHT, OUT, AUDIO |
| IFF M1/M2/M3A/MC; M4 | OUT/ON/TEST; OUT/ON |
| IFF RAD; IDENT | MON/OUT/TEST; MIC/OUT/IDENT |
| IFF master | EMER, NORM, LOW, STBY, OFF |
| IFF code selector | ZERO, B, A, HOLD |
| Datalink power | AUX, OFF, ON |
| Datalink antenna | UHF1 upper/DL lower, UHF1 lower/DL upper |
| Datalink reply; CAINS; antijam | CANC/NORM; TAC/CAINS WAYPT; A-J/NORM/TEST |
| Beacon mode; power | ACLS/SINGLE/DOUBLE 1/DOUBLE 2/DOUBLE 3/DOUBLE 4/DOUBLE 5; OFF/STBY/ON |

IFF master/code and datalink power required correcting the BIOS metadata order;
model rotations and labelled panel detents agree with the corrected order above.
Datalink antenna follows BIOS metadata despite reversed keyboard action labels.
These four controls additionally require the inspected F-14B model fingerprint.
Keyboard command values alone were not treated as exported-state labels.

HUD mode and navigation-steering buttons rotate to indicate their individual
latched selection. Missing or contradictory bits remain independent evidence;
they do not create an exclusive composite. The old `PLT_HUD_MODE` string defaults
to takeoff without checking the takeoff argument and remains unpromoted. Power
and approach-source selections do not prove display operation, valid guidance
or autopilot coupling. HSD ECM/override are documented as nonfunctional with
F-14B ALR-67. Exterior-light settings do not certify illumination; supplementary
position lights remain steady with weight on wheels despite FLASH selection.

Installed clickable definitions mark datalink antenna/reply/antijam as having no
function. IFF CODE HOLD is also documented nonfunctional. These positions remain
observable, with those qualifications. CAINS selection does not prove alignment
or waypoint loading. IFF TEST positions are spring-loaded; IDENT returns OUT
while its reply interval can continue. No selector proves test success, valid
keys, transmitted identity, replies or received data. Momentary IFF TEST/REPLY
and beacon ACLS-test pushbuttons remain outside this configuration pass.

The communications/mission pass adds seven selector states and eight independent
weapon-panel status lamps:

| Control | Decoded states, starting at raw 0 |
|---|---|
| Pilot UHF / RIO V/UHF squelch | OFF, SQL |
| RIO V/UHF modulation | FM, AM |
| ACM cover | CLOSED, OPEN |
| TCS acquisition | AUTO, MAN, AUTO SRCH |
| TCS field of view | NAR, WIDE |
| TCS slave selector | TCS, INDEP, RDR |

AM/FM selection applies to the ARC-182 UHF band (225–399 MHz), not proof of
transmission or reception. TCS selectors do not establish acquisition, tracking
or sensor alignment. FOV argument 88 has model draw keys 0/1 despite clickable
action limits -1/+1; that reading requires the inspected model fingerprint.

Weapon configuration uses the separate HIGH/LOW gun-rate, ON/OFF Sidewinder
cooling, ON/OFF missile-preparation and NORM/BORE missile-mode lamps. Each exports
`lamp_lit`/`lamp_unlit` independently. Dark, contradictory or missing pair members
cannot establish a unique configuration. Gun-rate HIGH/LOW indicates the
6,000/4,000-rpm selection, not actual firing; cooling/preparation indications do
not certify seeker temperature or missile readiness. ACM-cover opening can
automatically change these indications. The four similarly named button exports
use arguments 16000–16003 for momentary button travel and remain unpromoted as
configuration states.

Radio preset-knob outputs `PLT_UHF1_PRESETS` and `RIO_VUHF_PRESETS` are cyclic
rotation phases (raw 0–12), not unique preset numbers. The manual specifies 20
UHF presets and 30 implemented V/UHF presets, so interpreting raw plus one as
channel would be incorrect. The phase outputs remain unpromoted as channel readings. Instead, the guarded
`PLT_UHF_DISP` and `RIO_VUHF_DISP` text outputs publish displayed preset numbers
under the conditions below.

Radio display-based presets use the installed exporter's seven-character text:

| Display | Required fresh control context | Accepted text |
|---|---|---|
| Pilot UHF | PRESET frequency mode, function MAIN/BOTH/ADF, READ override not selected | ASCII-space-padded one/two-digit channel 1–20 |
| RIO V/UHF | PRESET frequency mode, function T/R, T/R&G or DF | ASCII-space-padded one/two-digit channel 1–30 |

Both currently exported a space-padded `1` during a passive live check. The
exporter inserts a separator after the third character of a six-character
indicator line. Interpretation strips outer ASCII spaces only; internal spaces,
decimal points, alphabetic/test/error text, blank strings, zero and out-of-range
numbers remain unavailable. Non-PRESET, OFF and RIO TEST contexts remain
unavailable. RIO READ shows frequency and LOAD is programming context. Pilot
READ descriptions conflict between manual sections, so READ remains excluded
rather than assuming either content. Pilot READ selection is independently
published as `selected_NO`/`selected_YES`.

These readings mean **displayed preset number**, not verified tuned frequency,
active preset in every mode, reception or visible brightness. Raw display text
is preserved. Every required mode/READ input uses the same catalog, source and
fresh-receipt guards. A plausible number during a transition may still be literal
display content: latest completed receipts do not establish an atomic or settled
snapshot. The compiled display controller's full transition behavior has not
been verified; no inferred channel survives blank or incompatible text.

The remaining configuration pass adds 80 outputs: 35 categorical selectors,
26 numeric setting/constituent-digit readings and 19 TID option lamps.

| Group | Supported selections |
|---|---|
| ICS/radio routing | Pilot/RIO B/U–NORM–EMER amplifiers and COLD MIC–HOT MIC–RADIO OVERRIDE functions; RIO UHF2–BOTH–UHF1 transmitter, LWR–UPR antenna and DP–AUTO–BB KY mode |
| Countermeasure programming | Four CHAFF–JAMMER–FLARE load selectors; chaff burst quantity/interval categories including continuous/random; salvo, flare and jammer quantities/intervals |
| Radar/TID | Elevation bars, azimuth half-width, OUT–IN stabilization, LO–OFF–HI VSL; GND STAB–A/C STAB–ATTK–TV TID mode and display diameter; 19 independent option lamps |
| RIO armament | Attack mode, electrical/mechanical fuses, missile speed/option, single/pairs, step/ripple, A/G gun, selective-jettison selector/cover, rack/tank/station selections; quantity and interval settings |
| Numeric codes/address | IFF Mode1/Mode3 selected codes, datalink address suffix and frequency wheel settings |

ICS amplifier and function order is verified against installed draw/input
bindings. The deprecated `RIO_ICS_UHF_LWR` three-position alias remains excluded;
`RIO_ICS_UHF_UPR_LWR` is the verified two-position source. KY mode is documented
nonfunctional with the simulated KY-28. These selections do not prove audio
routing, microphone activity or transmission.

Countermeasure load-type raw 0/1/2 is CHAFF/JAMMER/FLARE. Model roller geometry and
the ALE-39 texture resolve conflicting keyboard action names; those four rows
require both assets. The DCS load-selector setting does not establish the actual
mission-editor cartridge load. Chaff burst categories retain the printed
1/2/3/4/C/R and .1/.2/.5/.7/1.0/R labels. C is continuous, R random; the manual
specifies actual programmed intervals .125/.25/.5/.75/1.0 seconds for the five
numeric printed marks, so no fixed numeric duration is assigned to random.

| Numeric setting | Reconstruction / values | Qualification |
|---|---|---|
| Chaff salvo quantity | 1, 2, 4, 6, 8, 10, 15 | Selected number of salvos |
| Chaff salvo / flare interval | 2, 4, 6, 8, 10 seconds | Not measured dispensing timing |
| Flare / jammer quantity | 2, 3, 4, 6, 8, 10 / 1, 2, 3, 4 | Not actual remaining load |
| Jammer interval | `100*hundreds + 10*tens + units` seconds | Literal 000–999; manual operating range 1–299 and jammer cartridges unimplemented |
| TID range | 25, 50, 100, 200, 400 NM | Display diameter, not radar detection range |
| Radar scan | 1, 2, 4, 8 bars; ±10, ±20, ±40, ±65 degrees | Selected elevation bars and azimuth half-width |
| Weapon interval | `100*hundreds + 10*tens` ms | Selected interval, not observed release timing |
| Weapon quantity | `10*tens + ones` | Literal 00–99; normal clickable tens travel supports 00–39 |
| IFF Mode1 | `10*tens + ones`, digits 0–7 / 0–3 | Installed controls are narrower than manual 00–77 prose; format with two digits |
| IFF Mode3 | `1000*thousands + 100*hundreds + 10*tens + ones`, each 0–7 | Format with four digits; not verified transmitted identity |
| Datalink address | `10*high + low` | Two-digit suffix only, not a complete address |
| Datalink frequency | `300 + 10*tens + ones + 0.1*tenths` MHz | Fixed leading 3; literal wheel settings may exceed manual operating range 300.0–324.9 MHz |

Composite values publish on the highest-order constituent's existing identifier;
its raw field still carries that original selector index. Supporting digits are
also exposed as selected digits. Every required input needs fresh compatible
receipts. These are helper-decoded selector indices, not animated drums: no
carry/center heuristic applies. IFF unused indices remain unavailable according
to the installed draw ranges. Leading zeros are a display-format requirement,
not a different numerical code. Literal out-of-operating-range settings do not
certify valid transmission, dispensing or release.

Radar stabilization uses model-confirmed draw 0/1 despite ±1 action values and
therefore retains a model dependency. TID option buttons are momentary, so the
19 independent status-lamp outputs are used instead. Their exported zone gates
are [0.5,0.6) for Zone1 and [0.75,1) for Zone2, not the ordinary lamp threshold.
Dark or contradictory members do not establish a unique option. VSL is
spring-centered; no actual scan, tracking or target acquisition is inferred.

Armament station1/8 high selection means B/lower pylon (`selected_SEL_B`), while
SW and WPNS/MER TER functions are documented nonfunctional. Selective jettison
returns SAFE; its indication does not establish jettison completion. A/A LAUNCH
and NEXT LAUNCH remain momentary action exports. The 44-position weapon-type
wheel remains raw: independent printed-label registration was not established
for its TURN/SPARE/BLANK and weapon entries. No cockpit controls were operated
for this audit.

Engine fuel-cut exports still carry unresolved argument TODOs and remain
untrusted. Continuous throttle, flap, lighting and canopy controls require their
own position semantics; pushbuttons do not establish completed actions.

### Named selectors and RIO BDHI OFF context

Seven control exports publish standalone categories from decoded enum values:

| Control | Decoded states |
|---|---|
| Fuel quantity selector | 0 EXT, 1 FEED, 2 WING |
| AHRS mode | 0 COMP, 1 SLAVED, 2 DG |
| AHRS hemisphere | 0 N, 1 S |
| F-14B master-test selector | 0 OFF, 1 LTS, 2 FIRE DET/EXT, 3 INST, 4 OBC, 5 EMERG GEN, 6 WG SWP, 7 FLT GR DN, 8 FLT GR UP, 9 D/L RAD, 10 STICK SW |
| Master-test pull position | 0 pushed in, 1 pulled out |
| HCU IR/TV (TCS) button | 0 not selected, 1 selected |
| HCU RDR button | 0 not selected, 1 selected |

These states describe controls, not successful tests, sensor operation, target
acquisition or measured heading/latitude. F-14A MACH LEV is absent from this
F-14B test-selector export. HCU buttons are reported independently; both requested
buttons unselected can mean DDD/TID cursor mode, not HCU OFF. Coupled elevation
interpretation still requires mutually exclusive RADAR/TCS context.

Fuel endpoint naming is resolved as **0 EXT, 1 FEED, 2 WING**. Earlier work
incorrectly inferred the opposite endpoint labels from clickable helper up/down
comments and static panel labels. Installed keyboard bindings name command +1
WING and -1 EXT; BIOS input 0 sends -1 and input 2 sends +1 through the same
device/command. A repeated live comparison returned the requested enum unchanged:
ten samples at each endpoint and 25 at center across 45 distinct state revisions.
This rules out the suspected command-to-draw inversion. FEED was restored.
Counter values were transient during switching and were not used as independent
evidence of tank inventory. Missing/incompatible selector receipts still report
`selected_unknown` without discarding the displayed quantity.

`RIO_COMP_FLAG` publishes `range_OFF_source_clear` at 0,
`range_OFF_source_asserted` at 65535 and `intermediate_indication` between them.
The exporter names argument 29105 as the RIO compass OFF flag, and the manual
identifies BDHI OFF as range-window validity context. Endpoint polarity transfers
the reviewed pilot convention. The installed F14B cockpit has no corresponding
29105 animation or moving RIO flag mesh; pilot flag 19105 belongs to a separate
pilot-panel quad. Fixed-camera ModelViewer comparisons at (RIO, pilot) argument
pairs (0,0), (1,0) and (0,1), repeated with the F-14B default livery, show no
visible OFF cover or range-window change. Saved session data confirms the default
livery and asserted RIO argument. The fixture visibly moved the neighboring
pointers/drums, providing an animation-loading check. This supports a visual
flag omission in the inspected model, not a different RIO polarity.
Status `source-declared-transferred-OFF-context` remains source context, not
renderer-confirmed glyph visibility or independently proven reception. Heading
and bearing remain independent of this range flag.

Evidence is the installed F-14 module, `Module.lua` enum helpers, cockpit
`clickabledata.lua`, pilot keyboard bindings, `draw_args.lua`, and the Heatblur
manual's AHRS/master-test, HCU interface and TACAN BDHI sections. These source
categories require matching exporter, catalog, aircraft and fresh receipts;
unrelated artwork is not a dependency. Unknown enum values remain unavailable.

### Warning and status lamps

Explicitly reviewed `lamp` entries publish `lamp_lit` or `lamp_unlit` in
`categorical_state`, with no numerical engineering reading. The installed
`defineIndicatorLight` helper allocates one bit and exports 1 when its source
argument is at least 0.3, otherwise 0. Its module/helper and exact packed catalog
output are required, together with shared aircraft/source checks and a current
receipt. An unreceived lamp is unavailable, not implicitly unlit. The Boolean
export does not retain dimming or animation position, and these lamps do not
require unrelated gauge artwork assets.

| Reviewed family | Channels |
|---|---:|
| Pilot `PLT_WARN_*` warning lamps | 49 |
| RIO `RIO_CAD_*` caution/advisory lamps | 14 |
| Pilot/RIO master caution | 2 |
| Left/right engine fire | 2 |
| Radar-altimeter warning/test | 2 |
| HUD operating lamps, excluding threat lamps | 7 |
| VDI lamps, excluding nonfunctional ALT LOW | 13 |
| RIO DDI lamps | 39 |
| Jettison, hot trigger, gear, refuel probe and master-test GO/NOGO | 6 |

These are literal exported lamp indications. A lamp alone does not establish
physical equipment health, actual configuration, or a received command. Master
caution flashes, so an unlit snapshot does not prove that every caution condition
has cleared. The Heatblur manual marks several VDI/DDI datalink-dependent
functions unmodelled; their lamp states do not establish real datalink message
reception. FILM LOW does not establish working recording equipment or remaining
film inventory. The manual marks `PLT_VDI_LIGHT_ALTLOW` nonfunctional and directs
the pilot to the radar-altimeter warning light; it is not promoted.

The catalog's `RIO_CAD_AWG9COND` description incorrectly duplicates C D HOT.
Argument 2217 and the manual identify AWG-9 COND; C D HOT is separately bound to
2209. DDI identifiers `10WAYPT`, `COIVEC` and `SEACDUB` retain their source names
while the interpretation records the printed TO WAY PT, COL VEC and BEAC DUB
labels. VDI `APCLR` denotes the printed A/P CPLR lamp. Exact output specifications
are preserved rather than rewriting the installed catalog.

Source checks use the installed F-14 module's indicator-light definitions and
`Module.lua`'s `defineIndicatorLight`/`defineGatedIndicatorLight`. Meaning and
limitations were cross-checked in the installed Heatblur manual's pilot center
panel, pilot left instrument panel, RIO right instrument panel, RIO right knee
panel and RIO right console sections. HUD SAM/AAA/AI and other ALR threat outputs,
ambient lighting and lossy gauge-as-light aliases are outside this promotion.

Altitude and pressure-setting counters use lower-order phase to decode supported
advancing carries. A reversible live pressure-knob sweep crossed 29.99/30.00 inHg
and 1,000 ft. A separate sweep with two-second settling reproduced all 17 sampled
positions exactly in both directions, including all nine raw drum/pointer fields.
The original pressure setting was restored and its raw values matched the start.

For a forward drum, a quantized numeral center retains its digit. An off-center
drum retains the preceding numeral when its fractional advancement interval
admits a phase no greater than a possible lower-place phase. Overlapping
quantization intervals now permit a qualified estimate; disjoint leading phases
and intervals crossing numeral boundaries remain ambiguous. This replaces
the fixed 70% cutoff with a dimensionless phase-ordering convention. It is a qualified display rule,
not a recovered universal controller equation. It prevents a leading
pressure drum between 2 and 3 from turning a 29.91 setting into 39.91. Pressure
is assembled from the finest drum upward and rounded only after the complete
counter is assembled. A snapped fine endpoint can represent the registered zero
glyph when every coarse drum is centered; an off-center coarse carry at that seam
remains ambiguous. Unsupported phase ordering and interval boundaries remain
unavailable; off-center is not itself evidence of motion or invalidity.

Altitude applies this rule to the thousands drum, together with the continuous
fine pointer when it agrees with the hundreds drum. Otherwise the complete
drum indication supplies the fine coordinate. The settled trace includes approximately
993 ft with the thousands drum already past its midpoint toward 1; the lower
reading keeps the displayed value below 1,000 ft. Ten-thousands off-center carries use the same preceding-numeral convention,
applied recursively after decoding the lower thousands and fine reading. This
extension is an inference from registered numeral order and the shared altimeter
controller; that drum did not cross a boundary in the live trace.
Pointer/hundreds agreement is checked in displayed feet rather than requiring
two raw codes. The observed one-foot window selects the pointer as the fine
coordinate; it is no longer a rejection threshold. A missing or more distant
pointer yields a qualified drum-derived altitude with disagreement context.
Every required drum must still be fresh and interpretable. Opposite sides of a
rollover are not averaged or treated as coherent by circular proximity. This
source-selection rule is not sensor accuracy or proof of an atomic frame.

BDHI uses reversed numeral coordinates: `q = (-10 * argument) modulo 10`.
For a coarse drum, floor applies to this numeral coordinate, not to the raw
argument. Quantization intervals reverse direction too. Decode the continuous
fine drum first, then the tens drum, then the hundreds drum using each complete
lower-place phase. Intermediate coarse drums use the same preceding-numeral
convention with the same upper/lower phase-ordering check; unambiguous
registered centers retain their digit. This supports a synthetic 99.5 nmi carry pose without
rounding it prematurely to 100.5 or interpreting reversed raw order as distance.

Readings that actually use an off-center ten-thousands or BDHI coarse drum have
status `source-derived-transferred-carry-estimate`. Their reason states that the
carry convention is transferred, not live-verified for those drums. This differs
from the pressure/thousands evidence: geometry establishes adjacent numeral order,
but floor additionally assumes the upper drum is advancing before the lower
places wrap. The upper/lower phase ordering is a declared convention, not a
recovered universal controller constraint. Synthetic rollover and quantization tests validate
the implementation and orientation; they do not prove simulator carry timing.

Pressure and BDHI fine 0/1 endpoints can yield a literal zero digit when centered
coarse digits identify the displayed counter. This does not establish an exact
physical quantity at the seam. Off-center endpoint carries remain unavailable,
and BDHI range OFF must be exactly hidden. Unsupported phase ordering, changed
sources and missing/stale primary dependencies remain unavailable. Altitude
pointer disagreement instead qualifies the drum-derived estimate. These outputs are display
estimates, without independent reception-validity or sensor-accuracy claims.
Neither pressure nor BDHI has the decoded getter used to cross-check fuel rounding.

Fuel and BINGO counters are assembled from the continuous hundreds-drum
coordinate upward, applying the preceding-numeral convention before rounding the
complete display to 100 lb. Trailing tens and units are fixed zero; fractional
pounds are not inferred from animation. A reversible live BINGO decrement from
4,000 lb reproduced an upstream getter of 4,900 while the higher drum was between
3 and 4 and the hundreds drum still indicated 9. The mismatch persisted during
a ten-second hold. Carry-aware reconstruction gives a 3,900-lb display estimate.
The original setting and raw drum values were restored.

The `DISP` raw integer remains the original DCS-BIOS value, even when the
reconstructed reading differs. Agreement with the exporter's independent-rounding
formula is diagnostic only: update skew, an ambiguous getter-rounding boundary,
or a mismatching getter no longer suppresses an otherwise supported drum estimate.
The getter is optional diagnostic data: its absence or invalid raw value does
not suppress a reading reconstructed from valid drums. An unavailable getter
remains null in the raw host field. Required drums, source/catalog identity,
freshness and reconstructed range remain guarded. Diagnostic reasons describe
disagreement without asserting its cause is known.

The exporter clamps an independent-formula overflow strictly below 1% of its
allocation maximum to that maximum; larger overflows retain an old value. Reasons
retain this distinction when the formula can be evaluated unambiguously. The
allocator source `MemoryAllocation.lua` remains fingerprint-pinned alongside the
aircraft module and helper so those diagnostics do not silently survive source
drift. The derived reading comes from drum assembly, not this getter policy.

BINGO uses a display-estimate qualification backed by the captured mismatch;
off-center quantity carries use `source-derived-transferred-carry-estimate`.
The live BINGO case does not establish every fuel-system carry or the exact
internal selected threshold during animation. Fully centered counters preserve
literal values such as zero and 4,000 lb, including finest-drum zero. Finest
endpoint ambiguity with off-center upper drums, unsupported carry sectors,
missing/stale drums and changed source/catalog bindings remain unavailable.
Selected L/R readings name EXT/FEED/WING for selector 0/1/2 respectively;
missing or incompatible selector context reports `selected_unknown` without discarding the
displayed number. That number must not be assigned to a specific tank group.

For pressure and fuel, a valid assembled interval crossing only a final rounding
boundary now produces a qualified estimate. The numeric value is the rounded
interval midpoint; its reason lists both possible rounded values in inHg or lb.
Status is `source-derived-quantization-boundary-estimate`, preserving prior carry
qualification in the reason. This does not relax rollover ambiguity or claim
an exact glyph. `reading_bracket` remains reserved for adjacent painted marks.

Available BDHI captures have the OFF flag exposed, so they provide no live
validation of its transferred coarse-carry convention. Clock hands remain
separate cyclic readings: adding their fractional parts would double-count time,
and correlation does not establish running state or elapsed hours.

Categorical labels use `categorical_state`, leaving numeric `reading` null.
Received in-domain float positions between the reviewed endpoints report
`intermediate_indication`. This identifies an intermediate display position,
not motion, actuator state or a fully visible glyph. Endpoint labels are not
expanded using guessed thresholds. Missing/out-of-domain required paired inputs
remain unavailable, boolean lamps retain their own domain, and numeric OFF/failure
gates are unchanged.
IAS exposes `reading_bracket` in knots for adjacent painted marks; it is not a
physical accuracy interval. Selected fuel counters also include their tank group
in `categorical_state`. Expiry/disconnect clears numbers, categories and brackets.

Composite readings retain the raw field of their hosting catalog output:
IAS on `PLT_AIRSPEED_NEEDLE`, coupled Mach on `PLT_AIRSPEED_INNER`, full altitude
on `PLT_ALT_METER_10000`, pressure setting on `PLT_ALT_METER_SMALL_1`, and BDHI
range on `PLT_COMP_ROLLER3`. These host rows assemble checked dependencies;
the raw value alone is not the composite reading. Fuel counters use their `DISP`
rows. Individual drums remain raw diagnostics. Fuel reconstructions use the
carry-aware assembly and getter consistency policy above. They are displayed
estimates, not a guarantee of atomic correctness during mechanical carries.
Oil, nozzle and the six active electronic engine display mappings are implemented
with distinct source/model and empirical qualifications.

Oil pressure uses separate 21-mark tables for each side, from 0 to 100 PSI.
At half argument they indicate approximately 44.63 and 44.83 PSI, so a linear
`100 * argument` conversion is unsuitable. F-14B nozzle position uses separate
11-mark tables from 0 to 100 percent open; the default-B face's printed 0–10
labels represent tens of percent. Both are `source-model-display-estimate`
readings. Source stops are aligned to intended endpoints within the recorded
3.5-degree paint allowance, not a certified accuracy bound. Existing model,
base/replacement atlas and livery-description pins bind these interpretations.
No independent oil/nozzle failure flag was established.

The active RPM, EGT and fuel-flow bars use compiled `ccEGIT` controllers.
The implemented mapping uses a frozen affine relation from raw counts to source
texture height, then the piecewise painted-scale lookup. It does not reuse the
rejected legacy model-bar projection, generic engine telemetry, or older TIT
scale. The BIOS `TIT` identifiers retain their names while indicating F-14B EGT.

| Channel | Captured raw domain | Calibration display observations | Independent holdout prediction / image |
| --- | --- | --- | --- |
| RPM | 27933–45189 | 71, 80, 90 percent, each ±1 percentage point | 85.03 / 85 ±1 percent |
| EGT | 9624–13562 | 500 ±50, 550 ±50, 620 ±20°C | 536.41 / 550 ±50°C |
| Fuel flow | 10766–36866 | 1200, 2100, 4300 lb/hour, each ±100 | 3083.70 / 3000 ±100 lb/hour |

The fit was frozen before the intermediate holdout was read, and the paired raw
window enclosed its image acquisition. Equal left/right values are one operating
condition. Values inside each captured raw domain carry
`empirical-display-estimate`; extending the unchanged affine relation over the
painted scale/export-domain intersection carries `extrapolated-display-estimate`.
This extension assumes untested controller linearity. It permits useful estimates
without additional calibration, and must not be described as verified full-range
conversion. Inputs outside the mapped scale remain unavailable without clamping.
The runtime profile retains the evaluated conversion and captured raw domain
used to qualify its result. The [evidence data](f14-gauge-evidence.json) records
fit derivation, calibration/holdout observations and source-scale provenance.

Visual readability and propagated anchor sensitivity are not guaranteed accuracy
bounds. For example, the fuel-flow holdout's nominal prediction is within its
image readability window, while anchor sensitivity spans approximately
2987–3181 lb/hour. The EGT lookup preserves the known 600°C scale-density change;
the holdout below 600°C does not independently test that transition. Display step,
printed division and underlying engine state are separate quantities.

The active avionics DLL, device initialization, EGIT definitions, three base
pages and three indication textures are fingerprinted with the existing source
checks. Drift, missing primary input, stale telemetry or wrong aircraft prevents
readings. These pins bind a build, not the empirical fit's accuracy.
Known INST selected and pulled (selector 3, push 1) is outside the normal-operation
evidence and withholds the estimate. OFF/unpulled context is identified as the
captured condition; other selections or missing test context retain estimates
with an explicit context qualification. They do not establish current glyph
visibility, display validity, or transient/failure behavior.

A passive follow-up found generic `LoGetEngineInfo` RPM near 71 percent at
BIOS RPM fraction 0.42625, while its temperature and fuel-consumption fields
were zero despite nonzero corresponding BIOS arguments. Those fields cannot
currently substitute for displayed EGT or fuel flow. The old unverified RPM
lookup would report about 46.89 percent at that same fraction and is rejected.
A passive `list_cockpit_params()` capture after a mission restart exposed 99
named parameters, including generic engine RPM but no named active EIG bar or
engineering-value parameters. The exposed temperature and fuel-consumption
parameters were zero at this operating point too. This closes that discovery
route for the sampled state; it does not prove parameters cannot appear in other
states. Startup argument motion while RPM is already near 71 percent also means
startup samples must not be treated as steady calibration points.

## Additional source/model promotions

Cabin pressure altitude uses 51 registered thousand-foot marks from 0 to
50,000 ft. LOX uses seven painted anchors from 0 to 20 liters and requires its
actual OFF flag hidden. The four control needles have separate seven-anchor
tables: tails run -15 to +35, up positive; rudders run -30 to +30, right positive.
These are `source-model-display-estimate` readings, without new rendered-pose or
live accuracy claims. Interpolation never extends outside the registered scale.

LOX also reports master-test selector/pull context: INST selected, INST selected
and pulled, INST not selected, or context unknown. These describe received
controls, not proof of active controller test state. The pointer supplies the
number even during a selected test; the implementation never substitutes the
manual's expected 2-liter test value or calls a test indication usable oxygen.

Brake categories use independent PARK/AUX pointer registrations. Red and green
correspond to the manual's 1,900–2,150 and 2,150–3,000 PSI bands respectively;
the boundary/unpainted region reports `band_boundary_indeterminate`. These are
categories, not continuous PSI measurements. The existing two-degree paint
boundary allowance remains explicit in the source-model evaluator.

Standby compass heading uses five cardinal artwork witnesses and wraps a full
turn to north. At neutral tilt within export quantization, assembly roll
is optional context. Forty model heading/roll combinations preserve the central
reference-ray intersection, so non-neutral or unknown roll permits a qualified
source-axis heading estimate. That central ray is not the actual fixed index:
the model's `LubberLine` material is attached directly to root 0 while the ball
rolls under node 637. Consequently even neutral-tilt roll invariance does not
establish the perspective-dependent reading against the fixed index. The
compass artwork is fingerprint-pinned.

Source geometry identifies the fixed index endpoints and 72 painted five-degree
ticks in `HB_F14_CPT_COMPASSBALL.dds`. Tick spacing is registered from pixels,
not assumed uniform in UV coordinates. An orthographic reconstruction can
intersect the posed ball with the index at texture row 145, the common short-tick
center, and check visibility against all posed triangles. This is a declared
viewing datum with five-degree paint precision; a missing reference-row
intersection does not prove that all adjacent painted ticks are hidden. The
cropped north seam also needs an explicitly estimated endpoint.

Two controlled renderer poses establish heading-times-tilt composition for the
fingerprinted node 638. At heading/tilt/roll arguments 0.375/0.25/0, the tick row
moves downward along the fixed index, matching that order and opposing the
alternative upward prediction. At 0.125/1/0 it crosses near the upper index,
corroborating the same order. These observations resolve composition, not
numerical accuracy under arbitrary viewing positions.

For non-neutral tilt, fresh compatible heading, tilt and roll feed the private
[compass geometry](../../crates/kiki-dcs/src/dcs_bios/reconstruction/compass_geometry.json).
The evaluator adds the circular painted-heading difference between the posed
and neutral-tilt assembly at the same roll to the established
`360 * heading_argument` base. Holding roll fixed makes the correction approach
zero continuously as tilt approaches neutral. This
preserves the existing neutral reference and avoids substituting an absolute
orthographic reading whose offset depends on viewing geometry. Status
`source-model-orthographic-heading-estimate` identifies the conditional estimate.
Absent or ambiguous visible reference-row intersections remain unavailable.
Neutral tilt continues to return the established phase heading even with missing
roll context, qualified as `source-model-axis-heading-estimate`; this fallback
does not claim a reconstructed fixed-index reading.

Standby attitude roll depends only on its own input and hidden OFF flag.
Pitch uses a qualified source-axis trim correction when fresh compatible pitch,
roll and trim are present. The private
[geometry data](../../crates/kiki-dcs/src/dcs_bios/reconstruction/standby_pitch_geometry.json)
contains the actual sphere triangles, pitch/roll rotation keys, symbol translation
keys and registered painted pitch rows. Both the base and default F-14B atlases
independently yield the same 18 long graduation centers; their color pixels are
not identical. The horizon center is inferred from symmetric nearby marks.

The evaluator poses the sphere through child pitch and parent roll, casts
orthographic rays through the neutral and translated symbol centers, and reads
their UV intersections against the painted scale. It adds only the relative
painted displacement to the established `70 * signed_pitch_argument` base.
Zero trim preserves that base exactly. This avoids substituting an absolute
orthographic reading whose offset depends on the viewing datum. The correction
varies with roll: near level it is about -5.17/+3.91 degrees at trim endpoints,
nearly vanishes at 90-degree roll and reverses at 180 degrees. A fixed scalar
trim addition would be incorrect.

Status `source-model-orthographic-trim-estimate` identifies this base-calibrated
geometry estimate. Near-level corrections agree with earlier coarse renderer
observations. Two fixed-camera banked pairs independently support the frozen
corrections: approximately +2 and -3 degrees observed, versus +2.49 and -3.44
predicted, with roughly one-degree image readability. These checks used opposing
35-degree pitch and 45-degree roll poses with opposing endpoint trim; no mapping
was refitted. They check direction and magnitude at those poses. The result is not
an exact perspective-correct cockpit reading or sensor accuracy claim. Both ray
hits must lie on registered pitch paint; a back surface cannot substitute for
an unmapped front surface. Missing or incompatible roll/trim, or unavailable
geometry, retains explicitly neutral-reference base pitch. Hidden OFF and fresh
compatible primary pitch remain required. Source-model and texture fingerprints
bind the geometry; the [evidence data](f14-gauge-evidence.json) identifies its
embedded data fingerprint for provenance checks.

Mach now admits positions inside registered visible mesh geometry that were
previously excluded by a blanket two-degree margin. Those positions carry
`registered-geometry-visibility-edge-estimate` qualification. Covered scale,
raw quantization intervals touching the actual visibility boundary and unprinted
Mach arcs remain unavailable. This is a geometry-based visibility estimate,
not a newly observed renderer boundary.

The 23 visual records include three EIG views of one component. Approximate
SVG/PNG spacing and omitted moving elements do not supply calibration points.
No unrelated simulator table or approximate redraw has been adopted as conversion authority.
The accepted mappings use the installed model animation and registered scale geometry.

### Additional exported instruments

RIO total fuel is reconstructed separately from arguments 2117/2118/2119 on
`RIO_FUEL_TOTAL_DISP`. The installed exporter uses the same decimal-drum helper
and 100-pound multiplier as pilot fuel; the model contains full-cycle drum
animations for these arguments. Reconstruction reuses the reviewed fuel carry
convention with an explicit transferred-evidence qualification, including for
centered readings. This does not establish independently observed RIO carry
timing. The raw getter is optional diagnostic data. Fresh, compatible RIO drums
are required; pilot fuel and selector state cannot replace them. No RIO reading
is silently substituted for a pilot reading.

ACM turn/slip arguments 6501/6500 publish qualified numeric display readings,
with signed raw coordinates retained for diagnostics.
The [F-14B NATOPS manual](https://server.3rd-wing.net/public/Bureau_VF31/Docs%20F-14%20r%C3%A9el/NAVAIR%2001-F14AAP-1%20-%20NATOPS%20Flight%20Manual%20-%20F-14B.pdf#page=244),
section 2.32.7, printed page 2-174, explicitly defines one **needle-width**
displacement as a four-minute turn (1.5 degrees per second). This resolves the
shorter wording in the [Heatblur manual](https://f14.manuals.heatblur.se/f14ab/cockpit/pilot/center_panel.html#turn-and-slip-indicator).
The side marks are approximately two needle widths from neutral; assigning
1.5 degrees per second to those marks would understate the indicated rate.

Installed model material 162 uses `HB_F14_CPT_TURN_N_BANK.dds`. Needle node 499
translates by 0.016236 m to the left and 0.016800 m to the right at arguments
-1/+1. Its painted-face mesh spans approximately 0.004677 m horizontally.
With signed argument `a = 2 * raw / 65535 - 1`, the investigated indicated-rate
estimate is `5.20694 * a` for negative arguments and `5.38798 * a` otherwise,
in degrees per second, right positive, on `PLT_ACM_TURN_IND`. Neutral preserves zero. These are
orthographic source/model estimates: one texture pixel is roughly 4.6% of the
needle width, and no renderer-pose or live-rate comparison has been made.
The indication describes rotation around the aircraft vertical axis, not a
guaranteed compass-heading derivative. No independent instrument-validity flag
was established.

Ball node 498 has a projected horizontal mesh width of approximately 0.004434 m.
Its translation supports signed displacement of `3.29590 * a` on the negative
side and `3.27074 * a` on the positive side, in projected ball widths from neutral.
`PLT_ACM_SLIP_BALL` publishes this display displacement, not sideslip angle or lateral acceleration.
NATOPS describes a damped inclinometer that moves off center during an
uncoordinated turn; it supplies no physical-unit ball calibration. A categorical
centered region would additionally need explicit bracket-edge registration.
Both readings use `source-model-display-estimate` status and retain these
qualifications in their reasons. Each requires its own fresh, catalog-compatible
input and the inspected model and turn/slip texture fingerprints; neither
requires the other channel. They flow through the existing gauge batch and
world-model publication. The source projection is a geometric diagnostic, not
an occlusion-correct renderer capture.

### RIO clock and flight instruments

The RIO clock, altimeter/barometric setting, BDHI and standby attitude reuse
pilot conversions only after comparing their exported bindings, animation
tables and mesh UV coordinates. RIO material `HB_F14_CPT_GAUGES_RIO` uses the
same base gauge atlas. The inspected default livery overrides the pilot gauge
material only; RIO source checks require the model, base atlas and livery
description, without depending on the pilot BU atlas. RIO channels always
consume RIO dependencies; pilot receipts cannot substitute for missing data.

- Clock hours and minutes match directly. Model evidence identifies
  `RIO_CLOCK_T` (4153) as timer seconds and `RIO_CLOCK_TS` (4152) as timer
  minutes, despite the exporter names. Both are hands, separate from timer
  button argument 1053. Hand readings wrap at one revolution and do not prove
  timer running state or cumulative elapsed time.
- Altimeter pointer, altitude drums and barometric-setting drums have matching
  animation tables and UV coordinates. They reuse the pilot counter algorithms
  with transferred-carry qualifications and the same ambiguous-seam handling.
- BDHI card, bearing pointers and distance drums match their pilot equivalents.
  Bearings use the RIO card. Distance requires source-declared RIO OFF argument
  29105 at zero. No corresponding model animation was found for that flag, so
  its rendered glyph is not classified; the range reason preserves this limit.
  The flag does not gate heading/bearings, which do not prove station reception.
- Standby OFF argument 19900 matches the pilot flag. Pitch argument 3333 matches
  the pilot pitch scale and publishes `70 * signed_argument` as
  `source-derived-neutral-reference-pitch`, with `trim_context_unknown`.
  RIO reference-symbol trim argument 6157 is not exported and its translation
  differs from the pilot symbol; pilot trim compensation is not reused.
- RIO standby roll argument 19901 rotates in the opposite direction to the pilot
  animation. Its clockwise-horizon indication is `-180 * signed_argument`.
  The parent transforms do not cancel this sign difference. Both attitude
  readings require the RIO OFF flag hidden; neither requires the other reading.

RIO IAS/Mach arguments 250/251 match the pilot moving-scale animations, geometry
and UV coordinates. The static scale faces and mask geometry also correspond,
supporting reuse of the coupled conversion and existing Mach visibility limits.
IAS uses its own needle; Mach requires both RIO inputs. Pilot inputs cannot fill
missing RIO receipts. These RIO meshes require the base gauge atlas rather than
the pilot BU atlas. The effective indication domains and interpolation
qualifications described above still apply.

RIO chaff, flare and jammer counters publish displayed counts from 0 to 99 using
their own tens/units drums (arguments 392–397). Their rotation tables and numeral
atlas match the reviewed forward decimal fuel drums. Reconstruction reuses the
qualified phase-ordering carry convention; exact countdown carry timing is not
independently established. Ambiguous numeral seams and inconsistent phases remain
unavailable. The old independently rounded getter is optional diagnostic evidence:
a disagreement is reported without suppressing a supported drum estimate.
These readings describe counter displays, not verified loaded or dispensable
inventory. Latest drum receipts do not establish an atomic simulator frame.

### Ammunition, gun lead and recording-time displays

The pilot ammunition drums (4060–4062) and gun-lead drums (2270–2272) share
forward decimal numeral mapping. Their ordered UV arrays and animations match;
painted numeral centers register phases 0.0–0.9 as digits 0–9. They reuse the
qualified decimal carry convention at unit resolution. These pilot meshes use
the default F-14B BU atlas, so their required assets differ from RIO counters.

`PLT_AMMO_DISP` publishes 0–999 displayed rounds. The Heatblur manual describes
a normally 676-round, manually resettable counter. The raw getter's maximum 690
is an exporter bound, not a smaller printed display scale. The unsigned getter
remains optional diagnostic data; it does not veto complete drum reconstruction.
Displayed rounds do not establish physically loaded or dispensable ammunition.

`PLT_GUN_LEAD_DISP` publishes the selected gun-elevation lead in mils. The three
drums supply magnitude and argument 2273 supplies the sign: zero is plus, one is
minus. The sign is also published categorically; missing or intermediate sign
withholds the signed value. The manual's normal adjustment range is −263 to +87
mils. A readable three-digit value outside that range is retained with an
explicit qualification, not represented as a validated operational setting.
Its raw unsigned getter remains unchanged and separate from the signed reading.

`RIO_RECORD_MIN_HI` anchors the complete MIN REMAIN display while retaining its
raw high drum. Arguments 11600/11601/11602 are hundreds/tens/ones; their animation,
numeral UVs and geometry match reviewed RIO decimal drums. The composite publishes
0–999 displayed minutes and requires all three RIO receipts. There is no
composite exporter getter. The installed Heatblur manual explicitly states that
AVTR is not modelled in DCS: the display does not establish recorder activity,
actual usable tape time or tape capacity.

All three conversions use transferred carry conventions, not independently
observed countdown timing. Ambiguous seams and inconsistent drum phases remain
unavailable; latest received records are not an atomic simulator frame.

### Panel mode and status indications

Pilot and RIO altimeter STBY flags reuse the inspected hidden-at-zero,
red-STBY-at-one mapping. Both publish backup-mode metadata with explicit
intermediate animation; neither gates or invalidates reconstructed altitude.
The RIO mesh matches the pilot glyph and exposed pose, with a different hidden
offset. Each retains its own cockpit inputs and artwork dependencies.

Pilot TACAN PLT/NFO command lamps and both cockpits' GO/NO-GO lamps retain the
exporter's boolean domain: zero unlit, one lit. The installed helper thresholds
the source animation at 0.3. GO/NO-GO are BIT-result indications; neither these
lamps nor a command lamp independently certifies reception or equipment health.
Their interpretation is source-defined and does not require a gauge texture.

The RIO TACAN command window registers zero as NFO and one as PLT, using its
own window geometry and RIO roller artwork. It reports displayed authority;
the command-control position is not substituted for the indicator.

All eight weapon-station windows share the registered positions zero BLACK,
one-half CHECKERBOARD and one WHITE. The manual describes these as not loaded
or not ready, selected and ready, and ready respectively. On the ground,
checkerboard has additional rail-lock/arming semantics. Runtime reports the
glyph indication without independently asserting inventory, rail locks, arming
or launch authorization. The shared registration identifies intended glyphs,
not exact visibility of every painted pixel at every viewpoint. Other positions
remain intermediate, with export quantization allowed at registered stops.
These windows use their dedicated ACM indicator texture, not the gauge atlas.

HSD BIT argument 15079 publishes intended clear/failure indications at zero/one.
White flags were registered hidden/exposed with mask argument 1042 at zero, but
the model also binds this mask to the standby-ADI twist argument. Actual white
pattern visibility at other mask poses is not asserted. The manual associates
exposed white flags with an HSD failure indication; this does not independently
certify HSD health. The model and base/default-B FRONT04 artwork establish the
mapping; it does not depend on the pilot gauge atlas.

RIO DDD range, radar mode, TID source and steering rollers publish the registered
painted label in `categorical_state`. Their dedicated RIO roller atlas and static
apertures establish readable intervals, including off-center labels; exact
nominal detents are not required. Full-glyph bounds include two atlas pixels of
registration margin and an additional inward 0.0002 argument allowance. The
complete export-quantization interval must fit. Gaps remain intermediate rather
than being assigned the nearest label. This is a geometry-qualified display
mapping, not a recovered simulator enum or confirmed radar operating state.
Blank positions and literal YYY/ZZZ artwork remain explicit, without invented
operational meanings. DDD range labels are categorical, not a target distance.

| Roller | Registered labels in argument order |
|---|---|
| DDD range | ±10 EXP, 5, 10, 20, 50, 100, 200, blank |
| DDD radar mode | MRL, A-G, VSL, OPTTRK, TWS MAN, TWS AUTO, RWS, PLM, PULSE, PD, PAL |
| TID source | SYMBOL, blank, WAY PT, ST, FIX PT, IP, HB, OWN A/C, TGT 1 |
| TID steering | MAN, DEST, TACAN, D/L, LD CLSN, PURST, LD PURST, CLSN, YYY, ZZZ, blank |

### Selected airspeed references, elevation and AHRS settings

Pilot IAS reference argument 2125 uses its registered approximately 80.90–194.89
knot curve. RIO IAS reference argument 253 has slightly different travel and
uses its own approximately 81.62–195.29 knot curve. These are selected reference
coordinates, not measured speed or established nominal adjustment limits.
RIO pointer numbering reverses the pilot roles: RIO pointer 1 is Mach and
pointer 2 is IAS. The painted bug tips require FRONT03 in addition to each
cockpit's appropriate scale artwork.

Pilot Mach reference 2126 and RIO Mach reference 252 share a card-relative
mapping; their registrations differ by less than 0.352 export count. Card motion
cancels from the selected coordinate, so no measured IAS/card input is required.
Modulo-one normalization unwraps into the registered Mach 0.4–2.5 printed arc;
the unprinted sector remains unavailable. One raw count of boundary allowance
covers quantization and the sub-count RIO difference without extrapolation.
Raw zero and maximum remain distinct diagnostics even though they select the
same Mach coordinate. A static IAS face may cover the selected Mach markings:
numeric publication is explicitly a latent reference, not a visibility claim.

RIO elevation arguments 2121/2122 share the asymmetric printed scale: signed
argument −1/0/+1 maps to −80/0/+60 degrees, with linear interpolation on each
side. Intended stops agree with the registered paint within approximately 0.34°.
The left arrow indicates radar antenna elevation. The right indicates commanded
radar elevation with HCU RDR selected, or TCS elevation with IR/TV selected.
Optional `RIO_HCU_RADAR`/`RIO_HCU_TCS` context must be mutually exclusive;
missing or inconsistent context leaves the angle available with unknown source.
The Heatblur manual's normal −76° to +54° radar-center command range does not
reduce the −80° to +60° printed display domain. These are indicated angles,
not independently verified pointing or target direction.

`PLT_AHRS_LAT_DIAL` reports selected latitude magnitude against the fixed FRONT05
index, using separate printed segments and retaining the blank sector as
unavailable. Approximate source endpoint readings are 1.51° and 1.04°: the
authored rotation is not a full revolution, so endpoints are not aliased or
forced to zero. Registration uses normalized authored quaternions and carries
approximately one-degree paint/source-axis precision. N/S selector context is
optional; this is a correction setting, not measured aircraft latitude.
`PLT_COMP_DIAL` remains the raw duplicate of the same argument.

`PLT_COMP_SYNC_NEEDLE` exposes signed normalized source-axis position −1 to +1.
Neither calibrated heading-error degrees nor a physical left/right assignment
is established. Raw 32767/32768 bracket source zero. Optional AHRS mode context
reports SLAVED or inactive COMP/DG; a centered inactive or unknown-mode needle
does not establish synchronization. FRONT05/model/livery checks apply, while
the latitude scale additionally requires the base and BU gauge atlases.

### NATOPS cross-check

The inspected F-14B NATOPS, NAVAIR 01-F14AAP-1, supports the following semantics.
Its operating descriptions do not replace DCS model/artwork registration.

| Section and printed page (PDF page) | Interpretation |
|---|---|
| §2.32.4, 2-172 (242) | IAS 80–850 knots, Mach 0.4–2.5, two independently set index pointers; no bug adjustment-travel limits specified |
| §2.31, 2-171 (241), and §2.32.4 | Probe extension and static-source error can affect indicated air data; no invented correction or additional display gate |
| §2.32.5, 2-173 (243) | Radar-altimeter range 0–5,000 ft, with OFF/pointer masking on loss of tracking |
| Figure 20-16, 20-36 (686) | LAT 0–90° with separate hemisphere; SYNC IND deactivated in DG/COMP; null used for synchronization in SLAVED |
| §41.10.5.10, 41-52 and Figure 41-31, 41-53 (860–861) | TCS/radar slaving, HCU IR/TV selection and optical FOV selection are distinct functions |
| §41.10.10, 41-63 (871) | Commanded antenna elevation is displayed in degrees in the PTID servo-test readout; not an EL needle calibration table |

This NATOPS check did not establish numerical TCS field-of-regard/FOV limits
or the EL scale endpoints. The −80°/+60° arrow mapping remains model/artwork
evidence. No new arbitrary validity restrictions follow from these cross-checks.

## Validation limits and acceptance

Offline tests cover extraction, missing/expired receipts, source/catalog/asset
drift, signed inversion, nonlinear and cyclic curves, OFF/test gates, coupled
inputs, malformed tables and unavailable mappings. Synthetic protocol fixtures
validate software behavior, not aircraft calibration. The lower coordinate endpoint accepts
only an export bin overlapping that registered endpoint, with an explicit
qualification; a full bin outside the registered scale remains unavailable. Model/paint registrations
and saved rendered poses support the adopted scales at readable tick precision;
computed decimal places do not imply equivalent instrument accuracy.

Every dependent flag/card input passes its own catalog and receipt checks.
Receipts describe latest completed records, not an atomic simulator frame.
Displayed BDHI bearing remains a pointer/card reading when reception is unknown;
it must not be treated as a confirmed station direction. No continuous drum
carry or exact trim compensation is inferred from isolated static poses.

The installed exporter is based on upstream DCS-Skunkworks DCS-BIOS commit
`85e3ba6b2e58fb9b1f7b1234b3e937db6ad47564`. Upstream supplies corrected fuel
bindings. Local fixes select AUX brake argument 9261, pilot clock timer argument
1099, and append standby pitch-reference trim argument 19103. The complete
matching distribution and generated catalog are installed, with existing network
settings and Export.lua preserved and the former installation backed up.

The profile pins the installed sources and refreshed output specifications.
The trim output exposes raw signed position, with angular conversion unavailable.
Upstream digit rounding remains visible as raw data; carry-aware reconstruction
corrects supported display estimates without changing the installed exporter.

No additional user-operated calibration campaign is required for the reviewed
source/model interpretation. Unidentifiable states remain unavailable rather
than receiving guessed calibration. Optional live comparisons use the
[capture runbook](../tools/gauge-capture.md).

## Runtime publication and replay

Set `dcs.install-path` to the inspected DCS installation and configure the active
Saved Games directory through the existing DCS settings. Runtime derives the BIOS
root from its resolved `doc/json` directory; it never substitutes the staged
upstream checkout. Missing paths or source-check failures retain catalog-decoded
raw diagnostics and explicit unavailable reasons without engineering readings.

The shared gauge DTO is in `kiki-core::gauges`. The telemetry contract owns its
wire definition, which the unified-state contract references. Every batch replaces
the preceding batch. HTTP/SSE publication checks the two-second source freshness
window; a periodic runtime tick also invalidates cached world-model readings.
Raw diagnostics remain present with unavailable status. Reconnect invalidates
receipts and reloads source checks; aircraft identity changes discard older
cockpit receipts. Passive gauge capture uses the same ingestion coordinator and
active exporter catalog: an F-14B to other aircraft to F-14B transition requires
fresh completed receipts even within the runtime two-second receipt timeout (`SOURCE_STALE_AFTER_SECS`). Capture now shares this
limit instead of the standalone parser's former five seconds. Old bytes may remain
in parser memory but cannot qualify readings. Completed records before the identity
boundary and records incomplete at the boundary do not establish new-session
receipts; completed following records can. Capture retains its per-output JSONL
arrays and fails startup on required source/catalog load errors.
A complete latest record is not an atomic simulator frame.

Rio preserves the gauge batch in its state cache and clears it when an older
Core omits it. Disconnects and fatal transport failures withdraw numeric readings
while retaining raw values and provenance; late snapshots cannot restore them.
This does not add spoken gauge reports or substitute gauge values
into physical flight telemetry. Old strict-schema clients require regeneration
before accepting the additional field.

Offline replay uses the same runtime packet handler and world-model publication:

```powershell
cargo run -p kiki-runtime --example replay_gauges -- <BIOS-root> <DCS-root> <capture.jsonl>
```

Replay checks serialized raw evidence, units, source identity, empirical and
extrapolated engine estimates, silent-stream expiry and replacement by legacy telemetry. Source files
are only read. Replay preserves recorded intervals, including timestamped
snapshot/end silence, so it takes approximately the recorded duration plus
processing overhead. The existing runtime clocks determine receipt expiry;
replay neither compresses gaps nor substitutes its own freshness threshold.
Packet timestamps are required nonnegative integers in monotonic order (equal
values are allowed). Supplied non-packet timestamps are validated consistently;
malformed records fail with line context rather than producing a success report.
The report aggregates historical readings and does not certify their final
freshness. The [capture runbook](../tools/gauge-capture.md) describes input
compatibility, timing validation and how to obtain capture files.

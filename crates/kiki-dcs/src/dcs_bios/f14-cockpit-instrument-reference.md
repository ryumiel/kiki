# F-14 Cockpit Instrument Reference

## Scope

This note is a visual reference companion to [f14-gauge-reading.md](f14-gauge-reading.md). It organizes pilot-cockpit instrument references for the F-14 Tomcat, with emphasis on indicators that use nonlinear scales, symbolic states, or mixed analog and digital readouts. The goal is to make it easier to map normalized DCS-BIOS values to real cockpit values or discrete display states, especially where linear interpolation is not sufficient. Where an image includes numbered callouts, those numbers are preserved in the tables below.

## Control Surface Position Indicator

![Control surface position indicator](./images/f14-cockpit-instrument-reference/control.png)

Shows control surface positions.

| Callout | Indicator | Function |
| --- | --- | --- |
| 1 | SPOILER | Spoiler position indicators. `DN` means down and flush with the wings. The up arrow means extended above the wing. The down arrow means drooped below the wing surface. |
| 2 | RUDDER | Shows left and right rudder position, marked `L` and `R`. |
| 3 | HORIZ TAIL | Shows left and right horizontal stabilizer position, marked `L` and `R`. |

## Wheels-Flaps Position Indicator

![Wheels-flaps position indicator](./images/f14-cockpit-instrument-reference/wheels-flaps.png)

Shows flap and slat position, speed brake state, and landing gear state.

### Slat States

![Slats power off or maneuver slats extended](./images/f14-cockpit-instrument-reference/off.png)

Power off or maneuver slats extended.

![Slats extended](./images/f14-cockpit-instrument-reference/slats-ext.png)

Slats extended.

![Slats retracted](./images/f14-cockpit-instrument-reference/slats-ret.png)

Slats retracted.

Flap position is shown by an indicator moving between `UP` and `DOWN`. The first marked section indicates the maneuver-flap range.

### Landing Gear States

![Landing gear power off or unsafe](./images/f14-cockpit-instrument-reference/off.png)

Power off or unsafe gear.

![Landing gear down](./images/f14-cockpit-instrument-reference/gear-down.png)

Gear down.

![Landing gear up](./images/f14-cockpit-instrument-reference/gear-up.png)

Gear retracted and doors closed.

### Speed Brake States

![Speed brake power off](./images/f14-cockpit-instrument-reference/off.png)

Speed brake system power off.

![Speed brake partial extension](./images/f14-cockpit-instrument-reference/brake-partial.png)

Speed brake partially extended and not moving.

![Speed brake fully extended](./images/f14-cockpit-instrument-reference/brake-out.png)

Speed brake fully extended.

![Speed brake retracted](./images/f14-cockpit-instrument-reference/brake-in.png)

Speed brake retracted.

## Hydraulic Pressure Indicator

![Hydraulic pressure indicator](./images/f14-cockpit-instrument-reference/hydraulic.png)

Shows hydraulic pressure for the combined and flight hydraulic systems.

- `SPOIL` ON/OFF flag: Indicates pressurization of the outboard spoiler module.
- `EMER FLT HI` and `EMER FLT LOW` ON/OFF flags: Indicate backup flight hydraulic system pressure when `HI` or `LOW` is selected.

## Electronic Instrument Group

### F-14A

![Electronic instrument group, TF30](./images/f14-cockpit-instrument-reference/instrument-group_TF-30.png)

Displays engine RPM, TIT, and fuel flow for each engine.

#### Engine RPM Indicator

A tachometer generator on the engine accessory gearbox drives the pilot RPM indicator for the high-pressure compressor rotor. The display is in percent, where `100%` corresponds to `14,583 rpm`. The low-pressure compressor rotor speed is not shown. Failure of the exhaust nozzle to close after afterburner shutdown, or during high-power non-afterburner operation, can induce an N1 overspeed condition and illuminate the corresponding `L` or `R OVSP/VALVE` caution light.

#### Engine TIT Indicator

The TIT signal is computed indirectly from compressor inlet temperature, compressor discharge temperature, and turbine exhaust temperature rather than from a direct measurement. The TIT limiter compares that signal to a preset maximum allowable value of `1,175 deg C` to limit TIT at high steady-state thrust. If either engine exceeds `1,215 +/- 15 deg C`, the indicator can trigger an overtemperature alarm tone in the pilot headset for up to 10 seconds, or until the condition clears sooner. On later or modified aircraft, that detection function was handled by the engine stall and overtemperature detection system instead.

#### Engine Fuel Flow Indicator

The transmitter is downstream of the main fuel control so the indication reflects fuel supplied to the basic engine for combustion. It does not indicate afterburner fuel flow.

### F-14B

![Electronic instrument group, F110](./images/f14-cockpit-instrument-reference/instrument-group_F110.png)

Displays engine RPM, EGT, and fuel flow for each engine.

#### Engine RPM Indicator

The RPM indicators have a range of `0` to `110%`.

- From `0%` to `60%`, the tape steps in `5%` increments.
- Above `60%`, the tape steps in `1%` increments.
- The upper segment flashes when RPM is increasing faster than `0.4%` per second in the `0%` to `60%` range.
- Nominal readings are `62%` to `78%` at idle and `95%` to `104%` at military power and above.
- At `107.7%` and above, the exceeded chevrons flash two to three times per second.
- At `20%`, a horizontal segment illuminates to indicate proper motoring speed for engine start.

#### Exhaust Gas Temperature Indicator

The EGT indicators use a nonlinear vertical scale from `0` to `1,100 deg C`.

- The compressed lower portion spans `0` to `600 deg C`.
- The expanded upper portion spans `600` to `1,100 deg C`.
- The display moves in `50 deg` increments in the compressed portion.
- The display moves in `10 deg` increments in the expanded portion.
- Normal indications are `350` to `650 deg C` at idle and `780` to `935 deg C` at military power and above.
- Above `940 deg C`, the exceeded chevrons flash.
- At `940 deg C`, the stall warning light and aural warning tone are activated for up to 10 seconds unless the fault clears sooner.

#### Fuel Flow Indicator

The fuel flow indicators use a nonlinear vertical scale from `0` to `17,000 pph`.

- The expanded lower portion spans `0` to `5,000 pph`.
- The compressed upper portion spans `5,000` to `17,000 pph`.
- The display moves in `100 pph` increments in the expanded portion.
- The display moves in `500 pph` increments in the compressed portion.
- Normal indications on deck are about `350 pph` during start, `950` to `1,400 pph` at idle, and about `10,100 pph` at military power and above.

The reading indicates only basic engine consumption and does not include afterburner fuel flow.

## Exhaust Nozzle Position Indicator

![Exhaust nozzle position indicator](./images/f14-cockpit-instrument-reference/exhaust.png)

Shows exhaust nozzle position on equal graduations from `0` to `5`, representing full closed to full open.

Approximate readings for afterburner levels:

| Reading | Meaning |
| --- | --- |
| `0.0` | Basic engine |
| `1.5` | Zone 1 |
| `2.4` | Zone 2 |
| `3.2` | Zone 3 |
| `4.0` | Zone 4 |
| `4.3` to `5.0` | Zone 5 |
| `5.0` | Pop open, throttle idle, weight on wheels |

## Oil Pressure Indicator

![Oil pressure indicator](./images/f14-cockpit-instrument-reference/oil.png)

Displays oil pressure for each engine.

- Range: `0` to `100 psi`
- Normal range: `25` to `65 psi`, varying with engine RPM
- The `OIL PRESS` caution light activates when either engine oil pressure decreases to `11 psi`.

Each engine oil supply line has a transmitter that continuously drives the oil pressure indicator and a separate oil pressure switch that drives the caution light. The indicator and caution light are electrically independent.

Notes:

- During cold starts, oil pressure may exceed `65 psi`. The `65 psi` limit should not be exceeded for more than 1 minute.
- Zero-g or negative-g maneuvers can cause oil pressure fluctuations and momentary illumination of the low-oil-pressure light.

## Radar Altimeter

![Radar altimeter](./images/f14-cockpit-instrument-reference/radaraltimeter.png)

Control and indicator for the radar altimeter.

| Callout | Control or indicator | Function |
| --- | --- | --- |
| 1 | Radar altimeter control knob | Fully counterclockwise turns the altimeter off. Rotating clockwise sets the altitude warning level. Depressing the knob starts the built-in test (BIT). |
| 2 | OFF flag | Shows when the system is off, power is off, or the system loses ground lock. |
| 3 | Low altitude warning light | Red light that illuminates when below the set altitude warning level. |
| 4 | Self-test light | Green light that should illuminate during BIT. The readout should also display `100 feet +/- 10`. |
|  | Low-altitude limit index | Small triangular bug moving along the outer edge to show the set altitude warning level. |

The indicator displays radar altitude above the ground on a single-turn dial calibrated from `0` to `5,000 feet`, with a decreasing scale that provides greater definition at lower altitude.

Note: Radio override does not disable the low-altitude warning tone.

## Servopneumatic Altimeter

![Servopneumatic altimeter](./images/f14-cockpit-instrument-reference/altimeter.png)

Control and indicator for the servopneumatic altimeter.

| Callout | Control or indicator | Function |
| --- | --- | --- |
| 1 | Altimeter readout | Displays altitude digitally on three drums for `10,000`, `1,000`, and `100` feet, plus a pointer on a circular scale for hundreds of feet. |
| 2 | Baroset knob | Sets local pressure in inches of mercury (`in. Hg`). This affects the local altimeter display only. CADC digital outputs remain referenced to `29.92 in. Hg`. |
| 3 | Local barometric pressure | The Kollsman window showing the barometric pressure setting. |
| 4 | Mode switch | Three-position switch, spring-loaded back from `RESET`. With power and CADC altitude data present, holding `RESET` for about 3 seconds selects servoed mode. If set to `STBY`, or if power or CADC data is absent for more than 3 seconds, the system switches to backup pressure mode. |
|  | STBY flag | Red `STBY` flag shown when the system is in standby mode. |

The servoed barometric altimeter combines a pressure altimeter with an AC-powered servomechanism. In primary mode, it displays altitude corrected for position error using CADC synchro output. In standby mode, it operates as a standard pressure altimeter using the static system directly and is no longer corrected for position error.

Notes:

- The primary servoed mode may be inaccurate below `10,000 feet`.
- In transonic flight, errors can be as much as `1,200 feet` above actual altitude MSL.
- In supersonic flight, errors can be as much as `4,000 feet` below actual altitude MSL.

## Airspeed Mach Indicator

![Airspeed Mach indicator](./images/f14-cockpit-instrument-reference/mach.png)

Displays indicated airspeed and Mach number.

| Callout | Control or indicator | Function |
| --- | --- | --- |
| 1 | Airspeed dial | Shows indicated airspeed on fixed scales and Mach number on a moving scale. |
| 2 | Indicated airspeed scale, outer | Readout for indicated airspeed up to `200 knots`. |
| 3 | Indicated airspeed scale, inner | Readout for indicated airspeed from `200` to `850 knots`. |
| 4 | Mach number scale | Moving scale showing Mach number relative to indicated airspeed. |
| 5 | Indicated airspeed index pointer | Can be set to a desired indicated airspeed. |
| 6 | Mach number index pointer | Can be set to a desired Mach number. |
| 7 | Safe Mach number index pointer | Shows safe Mach number calculated by the CADC. |
| 8 | Index knob | Pull-out and push-in positions set either the airspeed indexer or the Mach indexer. |

The instrument is a pitot-static system instrument with a fixed dial for indicated airspeed from `80` to `850 knots` and a rotating dial for Mach number from `0.4` to `2.5`. Two independent index pointers can be set manually. The air data computer computes maximum safe Mach as a function of pitot-static pressure corrected for standard-day temperature deviations. When safe Mach is exceeded, the `REDUCE SPEED` warning light on the pilot VDI illuminates.

Notes:

- On power failure, the safe Mach marker drives to the `12 o'clock` position.
- The airspeed and Mach indicator is not compensated for static-source position error. Under some atmospheric conditions, flight above `0.95 IMN` may generate destructive sonic booms.

## Vertical Velocity Indicator

![Vertical velocity indicator](./images/f14-cockpit-instrument-reference/vvi.png)

Shows vertical velocity in thousands of feet per minute.

It is a sealed case connected to the static pressure line through a calibrated leak and indicates rate of climb or descent. Sudden or abrupt attitude changes can produce erroneous readings because of changing airflow over the static probe.

## Angle-of-Attack Indicator

![Angle-of-attack indicator](./images/f14-cockpit-instrument-reference/aoa.png)

Displays angle of attack on a vertical tape from `0` to `30` units, corresponding to approximately `-10` to `+40` degrees of probe rotation.

Reference markers:

- Climb: `5.0`
- Cruise: `8.5`
- On-speed approach bar: `15`
- Stall warning marker: `29`

The angle-of-attack indexer and approach lights follow this indicator automatically.

Note: When landing mode is selected, the AOA symbol on the HUD is faulty. Use the standalone angle-of-attack indicator instead.

## Cabin Pressure Altimeter

![Cabin pressure altimeter](./images/f14-cockpit-instrument-reference/cabinpressure.png)

Displays cabin pressure altitude in `1,000-foot` increments from `0` to `50,000 feet`.

## Emergency Brake Pressure Indicator

![Emergency brake pressure indicator](./images/f14-cockpit-instrument-reference/brakepressure.png)

Displays hydraulic pressure available from the emergency brake accumulators to the auxiliary and parking wheel-brake systems.

| Scale | Function |
| --- | --- |
| PARK | Pressure available for parking brakes. Green indicates `2,150` to `3,000 psi`, red indicates `1,900` to `2,150 psi`. Green represents about 3 parking-brake applications. |
| AUX | Pressure available for auxiliary braking through the toe brakes. Green indicates `2,150` to `3,000 psi`, or about `13` to `14` applications. Red indicates `1,900` to `2,150 psi`, or about 5 applications. |

## Wing-Sweep Indicator

![Wing-sweep indicator](./images/f14-cockpit-instrument-reference/wingsweep.png)

Shows wing-sweep system status.

- Left pointer: Wing-sweep program position, also the maximum forward angle allowed at the current airspeed and altitude.
- Middle tape: Commanded wing-sweep position.
- Right tape: Actual wing-sweep position.
- Five indicator windows: Current operating mode.

## Bearing Distance Heading Indicator

![Bearing Distance Heading Indicator](./images/f14-cockpit-instrument-reference/bdhi.png)

Displays heading, bearing, and TACAN distance information.

| Indicator | Function |
| --- | --- |
| No. 2 bearing pointer | Indicates magnetic course to the tuned TACAN station or selected CDNU waypoint, depending on system selection. |
| Compass rose | Shows current aircraft magnetic heading. The top of the instrument is current heading. |
| No. 1 bearing pointer | Indicates bearing to the selected UHF or ADF station. |
| Distance counter | Indicates slant range to the tuned TACAN station in nautical miles. |

## Fuel Quantity Indicator

![Fuel quantity indicator](./images/f14-cockpit-instrument-reference/fuelquantity.png)

Shows fuel quantity in the aircraft tanks.

| Control or indicator | Function |
| --- | --- |
| BINGO readout | Shows the currently set BINGO fuel quantity. |
| TOTAL counter | Shows total fuel quantity in all aircraft tanks. |
| L and R counters | Show fuel quantity in the currently selected left and right tanks, as chosen by the `QTY SEL` switch on the fuel management panel. |
| FUS and FEED tapes | Show fuselage and feed-tank quantity. The left tape indicates left feed and aft fuselage tanks. The right tape indicates right feed and forward fuselage tanks. |
| SET knob | Sets BINGO fuel quantity. |

## Accelerometer

![Accelerometer](./images/f14-cockpit-instrument-reference/accelerometer.png)

Shows current aircraft g-load on the vertical axis.

- Scale range: `-5 g` to `+10 g`
- One pointer shows current g-load.
- Two memory pointers show the maximum negative and positive g-load reached.
- Press `PUSH TO SET` to reset the memory pointers.

## Liquid Oxygen Quantity Indicator

![Liquid oxygen quantity indicator](./images/f14-cockpit-instrument-reference/liquidoxygen.png)

Shows remaining liquid oxygen quantity.

- Graduated in `1 liter` increments.
- Includes an `OFF` flag that appears if indicator power fails.
- During `INST` test on the master test panel, the indicator should read `2 liters`.

## Caution-Advisory Indicator

![Caution-advisory indicator](./images/f14-cockpit-instrument-reference/caution.png)

Main pilot caution and advisory panel.

| Indicator | Function |
| --- | --- |
| PITCH STAB 1 and 2 | Inoperative pitch channels. |
| ROLL STAB 1 and 2 | Inoperative roll channels, or roll SAS failure. |
| YAW STAB OP | One inoperative yaw channel. |
| YAW STAB OUT | Two inoperative yaw channels, or yaw SAS failure. |
| EMERG JETT | `EMERG STORES JETT` button activated. |
| LADDER | Boarding ladder not correctly stowed. |
| ECS TURBINE | Non-functional. |
| INLET ICE | Ice accumulation detected in the left engine inlet. |
| FLAP | Flap system failure, or flaps down above `225 knots` indicated airspeed. |
| HZ TAIL AUTH | Lateral tail authority actuator failure, or CADC failure. |
| RUDDER AUTH | Rudder authority actuator failure, or CADC failure. |
| SPOILERS | Spoiler system failure causing several or all spoilers to lock down. |
| AUTO PILOT | Autopilot system failure. |
| L and R INLET | AICS programmer and/or system failure. |
| OIL PRESS | Left or right engine oil pressure below `11 psi`. |
| BLEED DUCT | High-temperature air leak in the engine compartments. |
| L and R RAMPS | Ramps not locked during critical flight conditions. |
| START VALVE | Starter solenoid air valve open after start. F-14B only. |
| OXY LOW | Low oxygen pressure, or less than `2 liters` of oxygen remaining. F-14A only. |
| L and R ENG SEC | Respective engine AFTC in secondary mode. F-14B only. |
| L and R OVSP/VALVE | Engine starter system malfunction or N1 rotor overspeed. F-14A only. |
| L and R GEN | Respective engine generator inoperative. |
| CANOPY | Canopy not down and locked. |
| BINGO | Aircraft fuel quantity at or below set BINGO quantity. |
| L and R OIL HOT | Respective engine oil too hot. |
| CADC | Air data computer failure. |
| HYD PRESS | Pressure in either engine hydraulic pump below `2,100 psi`. |
| L and R FUEL PRESS | Pressure below `9 psi` in the respective engine fuel boost pump. |
| L and R FUEL LOW | Fuel quantity below `1,000 pounds` in the aft and left or forward and right feed groups respectively. |
| WING SWEEP | Single-channel wing-sweep system failure. |
| RATS | RATS enabled. F-14B only. |
| TRANS/RECT | Failure in one or both transformer-rectifiers. |
| MACH TRIM | Mach trim actuator failure. |
| WSHLD HOT | Center windshield overheat. |
| LAUNCH BAR | Weight on wheels: aircraft kneeled, or throttle below MIL with the launch bar not up and locked. Weight off wheels: launch bar not up and locked, not within `15 deg` of center, or nose strut not fully extended. |
| INTEG TRIM | Trim-system failure or computer failure. |
| AHRS | Unreliable attitude or heading information from AHRS. |
| ENG FIRE EXT | Low pressure in the engine fire extinguishing container, about `90 psi` below nominal `600 psi`. |
| AUX FIRE EXT | Low pressure in the auxiliary fire extinguishing container, about `90 psi` below nominal `600 psi`. |

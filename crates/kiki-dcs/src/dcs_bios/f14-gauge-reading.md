# F-14 Gauge Reading via DCS-BIOS

How Kiki extracts real-world instrument values from DCS-BIOS's normalized gauge data.

For labeled instrument photos, indicator callouts, and dial-face reference images used by this note, see [f14-cockpit-instrument-reference.md](f14-cockpit-instrument-reference.md).

## The Problem

DCS-BIOS exports most F-14 gauge values as **needle positions**, not engineering units. The export pipeline is:

```
DCS cockpit argument (float, {0..1} or {-1..1})
  → defineFloat() in F-14.lua
  → linear map to u16 (0–65535)
  → UDP multicast frame
    → Kiki extract_normalized() → 0.0–1.0 float
```

The 0.0–1.0 float represents where the **needle sits on the dial face**, not a proportional engineering value. Real F-14 dials have non-linear scales — markings are compressed or expanded across the arc. There is no reverse function in DCS-BIOS.

### Normalization formula

Defined in `third_party/dcs-bios/Scripts/DCS-BIOS/lib/modules/Module.lua` (`valueConvert`):

```
mapped = output_min + (output_max - output_min) / (input_max - input_min) × (dcs_arg - input_min)
u16 = floor(mapped)
```

Notes:

- `valueConvert()` performs the linear mapping (`mapped`).
- `MemoryAllocation:setValue()` floors the mapped value to an integer.
- `defineFloat()` uses `output_max = 65535`, but some controls use smaller maxima (e.g., `define8BitFloat()` uses `255`, `defineIntegerFromGetter()` uses the caller-supplied max).

For `{0,1}` limits: `u16 = floor(dcs_arg × 65535)`.
For `{-1,1}` limits: `dcs_arg = 0.0` maps to `u16 ≈ 32767` (because the half-step `32767.5` is floored). Treat the midpoint as approximate due to quantization.

Kiki reverses this to `normalized = raw_u16 / max_value` in `AddressDef::extract_normalized()` ([telemetry.rs](telemetry.rs)).

## Current State in Kiki

### Already producing real values

| Telemetry field | Source control | Method | Real units |
|---|---|---|---|
| `altitude_ft` | `PLT_ALT_METER_10000/1000/100` | Drum digit composition | feet |
| `fuel_lbs` | `PLT_FUEL_TOTAL_DISP` | `defineIntegerFromGetter` (max 25000) | pounds |

### Stored as normalized (0.0–1.0), not yet accurately denormalized

Some downstream code currently applies **rough linear** conversions (e.g., `airspeed_normalized × 850`, `aoa_units × 30` (AOA **units**, not degrees), `radar_alt_normalized × 5000`). These are placeholders and do **not** match the real, non-linear dial faces described below.

**Units conventions (for this doc and LUTs):**

- **AOA is expressed in “units”** when sourced from `PLT_AOA_UNITS`.
- If we ever expose AOA in degrees, that should be a separate field derived from a real-value source (e.g., `LoGetAngleOfAttack()` in radians → degrees) and should not reuse the `PLT_AOA_UNITS` conversion.

**Known naming mismatch (current code):** some downstream snapshot fields are currently named like engineering units (e.g., `*_kts`, `*_deg`) but may temporarily carry **normalized** or **placeholder-scaled** values. Treat this document (and later the LUT contract) as the source of truth; the code will be aligned as LUTs are introduced.

| Telemetry field | DCS-BIOS control | Real-world gauge | Limits |
|---|---|---|---|
| `airspeed_normalized` | `PLT_AIRSPEED_NEEDLE` | IAS (knots) | {0,1} |
| `aoa_units` | `PLT_AOA_UNITS` | Angle of attack (units) | {0,1} |
| `radar_alt_normalized` | `PLT_RADARALTI_NEEDLE` | Radar altitude (feet) | {0,1} |
| `engine_rpm_l/r` | `PLT_ENGINE_RPM_L/R` | Engine RPM (% N₂) | {0,1} |
| `engine_tit_l/r` | `PLT_ENGINE_TIT_L/R` | Turbine inlet temp (°C) | {0,1} |
| `engine_nozzle_l/r` | `PLT_ENGINE_NOZZLE_L/R` | Nozzle position (%) | {0,1} |
| `hyd_press_comb` | `PLT_HYD_PRESS_COMB` | Combined hydraulic (PSI) | {0,1} |
| `hyd_press_fly` | `PLT_HYD_PRESS_FLY` | Flight hydraulic (PSI) | {0,1} |
| `speedbrake_ind` | `PLT_SPDBRK_IND` | Speedbrake position | {0,1} |
| `flaps_position` | `PLT_FLAPS_IND` | Flaps position | {0,1} |

### Not yet extracted at all

| DCS-BIOS control | Real-world gauge | Limits | Priority |
|---|---|---|---|
| `PLT_VSI_NEEDLE` | Vertical speed (fpm) | {-1,1} | High |
| `PLT_ACCEL_METER_NEEDLE` | G-meter (g) | {-1,1} | High |
| `PLT_ENGINE_FF_L/R` | Fuel flow (PPH) | {0,1} | High |
| `PLT_ENGINE_OIL_PRESS_L/R` | Oil pressure (PSI) | {0,1} | Medium |
| `PLT_CABIN_PRESS` | Cabin pressure (alt) | {0,1} | Low |
| `PLT_LIQU_OXY_NEEDLE` | Liquid oxygen (liters) | {0,1} | Low |
| `PLT_SWEEP_POS` | Wing sweep (degrees) | {0,1} | Medium |
| `PLT_BRAKE_PRESS_L/R` | Brake pressure (PSI) | {0,1} | Low |
| `PLT_STDBYAI_PITCH/ROLL` | Standby ADI attitude | {-1,1} | Low |
| `PLT_COMP_DIAL` | Magnetic heading (°) | {0,1} | Medium |
| `PLT_FUEL_AFT_L` | Fuel quantity AFT & L | {0,1} | Medium |
| `PLT_FUEL_FWD_R` | Fuel quantity FWD & R | {0,1} | Medium |
| `PLT_FUEL_LEFT_DISP` | Fuel left (lbs) | integer | Medium |
| `PLT_FUEL_RIGHT_DISP` | Fuel right (lbs) | integer | Medium |
| `PLT_FUEL_BINGO_DISP` | Bingo fuel (lbs) | integer | Medium |
| `PLT_CLOCK_H/M` | Clock time | {0,1} | Low |
| `RIO_CMDS_CHAFFCNT_DISPLAY` | Chaff remaining | integer | Medium |
| `RIO_CMDS_FLARECNT_DISPLAY` | Flare remaining | integer | Medium |
| `RIO_CMDS_JAMMCNT_DISPLAY` | Jammer remaining | integer | Low |

## Denormalization Strategy

### Tier 1: Direct integer values (no conversion needed)

These controls use `defineIntegerFromGetter` with `build_gauge_from_arguments()` — they already output real numbers:

| Control ID | Max | Real value |
|---|---|---|
| `PLT_FUEL_TOTAL_DISP` | 25000 | Total fuel (lbs) |
| `PLT_FUEL_LEFT_DISP` | 2500 | Left feed group fuel (lbs) |
| `PLT_FUEL_RIGHT_DISP` | 2500 | Right feed group fuel (lbs) |
| `PLT_FUEL_BINGO_DISP` | 25000 | Bingo fuel setting (lbs) |
| `RIO_FUEL_TOTAL_DISP` | 25000 | RIO total fuel (lbs) |
| `PLT_AMMO_DISP` | 690 | Rounds remaining |
| `RIO_CMDS_CHAFFCNT_DISPLAY` | 99 | Chaff count |
| `RIO_CMDS_FLARECNT_DISPLAY` | 99 | Flare count |
| `RIO_CMDS_JAMMCNT_DISPLAY` | 99 | Jammer count |

To use: `extract()` returns the raw u16 which IS the real integer value. No normalization.

### Tier 2: Linear gauges (simple scale factor)

Some F-14 gauges have **linear** scales where `normalized × range = real value`:

| Control | Normalized range | Real range | Conversion | Notes |
|---|---|---|---|---|
| `PLT_ENGINE_NOZZLE_L/R` | 0.0–1.0 | 0–100% | `n × 100` | Fully closed = 0%, fully open = 100% |
| `PLT_COMP_DIAL` | 0.0–1.0 | 0–360° | `n × 360` | Compass rose, linear rotation |
| `PLT_SWEEP_POS` | 0.0–1.0 | 20–68° | `20 + n × 48` | 20° full forward, 68° full aft |
| `PLT_FLAPS_IND` | 0.0–1.0 | 0–1.0 | identity | Position indicator (up/down) |
| `PLT_SPDBRK_IND` | 0.0–1.0 | 0–1.0 | identity | Retracted → extended |
| `PLT_CLOCK_H` | 0.0–1.0 | 0–12 hr | `n × 12` | Clock hour hand |
| `PLT_CLOCK_M` | 0.0–1.0 | 0–60 min | `n × 60` | Clock minute hand |

### Tier 3: Non-linear gauges (lookup table required)

These gauges have **non-linear dial faces**. Conversion requires a piecewise-linear lookup table (LUT) derived from the real F-14B gauge markings.

#### Airspeed Indicator (IAS)

The F-14B Combined Airspeed/Mach Indicator has a highly non-linear inner dial. Tick marks are compressed at higher speeds. Based on the F-14B NATOPS instrument panel:

| Normalized | Knots (approx) | Notes |
|---|---|---|
| 0.000 | 0 | Below minimum |
| 0.055 | 60 | Low speed limit |
| 0.110 | 100 | |
| 0.165 | 150 | Approach speed range |
| 0.250 | 200 | |
| 0.345 | 250 | |
| 0.440 | 300 | |
| 0.505 | 350 | |
| 0.555 | 400 | |
| 0.605 | 450 | |
| 0.650 | 500 | |
| 0.710 | 550 | |
| 0.755 | 600 | |
| 0.810 | 650 | |
| 0.860 | 700 | |
| 0.905 | 750 | |
| 0.940 | 800 | |
| 0.970 | 850 | |

> **Calibration required.** These values are estimated from gauge photography. Must be validated against in-game readings at known speeds. See [Calibration Procedure](#calibration-procedure) below.

#### Vertical Speed Indicator (VSI)

Limits: `{-1, 1}`. Non-linear — compressed at high rates. The F-14B VSI reads ±6,000 fpm.

| Normalized | fpm (approx) | Notes |
|---|---|---|
| -1.0 | -6000 | Full down |
| -0.85 | -4000 | |
| -0.70 | -2000 | |
| -0.55 | -1000 | |
| -0.35 | -500 | |
| 0.0 | 0 | Level flight |
| 0.35 | +500 | |
| 0.55 | +1000 | |
| 0.70 | +2000 | |
| 0.85 | +4000 | |
| 1.0 | +6000 | Full up |

> **Calibration required.**

#### Accelerometer (G-meter)

Limits: `{-1, 1}`. The F-14B G-meter reads -4g to +10g.

| Normalized | G (approx) | Notes |
|---|---|---|
| -1.0 | -4.0 | Negative limit |
| -0.50 | -2.0 | |
| -0.15 | 0.0 | Zero-g |
| 0.0 | +1.0 | 1g (level flight) — NOT centered |
| 0.30 | +3.0 | |
| 0.50 | +5.0 | |
| 0.70 | +7.0 | |
| 0.85 | +8.5 | |
| 1.0 | +10.0 | Positive limit |

> **Calibration required.** The G-meter is asymmetric (-4 to +10), so midpoint ≠ 0g.

#### Engine RPM (Tachometer)

Limits: `{0, 1}`. The F-14B RPM gauge reads 0–110% N₂. The scale is mostly linear but may have minor compression near endpoints:

| Normalized | % RPM (approx) | Notes |
|---|---|---|
| 0.000 | 0 | |
| 0.182 | 20 | |
| 0.364 | 40 | Ground idle ~55–60% |
| 0.545 | 60 | |
| 0.636 | 70 | Flight idle |
| 0.727 | 80 | MIL approach ~82% |
| 0.818 | 90 | |
| 0.909 | 100 | |
| 1.000 | 110 | Overspeed |

> **Likely near-linear.** Conversion: `rpm_pct ≈ n × 110`. Validate at idle and MIL power.

#### Turbine Inlet Temperature (TIT)

Limits: `{0, 1}`. The F-14B TIT gauge reads approximately 200–1200°C. Non-linear — compressed at low and high ends:

| Normalized | °C (approx) | Notes |
|---|---|---|
| 0.000 | ~200 | Cold |
| 0.10 | ~350 | |
| 0.20 | ~450 | Idle |
| 0.35 | ~550 | |
| 0.50 | ~650 | |
| 0.65 | ~750 | MIL power |
| 0.75 | ~830 | |
| 0.85 | ~920 | |
| 0.95 | ~1050 | |
| 1.00 | ~1200 | Redline |

> **Calibration required.**

#### Fuel Flow

Limits: `{0, 1}`. The F-14B fuel flow gauge reads in thousands of pounds per hour (PPH). Non-linear:

| Normalized | PPH (approx) | Notes |
|---|---|---|
| 0.000 | 0 | |
| 0.15 | ~1000 | |
| 0.30 | ~2000 | Idle |
| 0.45 | ~4000 | |
| 0.60 | ~6000 | |
| 0.75 | ~10000 | MIL power |
| 0.90 | ~20000 | Afterburner |
| 1.00 | ~30000+ | Max AB |

> **Calibration required.** Fuel flow is highly non-linear (logarithmic-ish).

#### Radar Altimeter

Limits: `{0, 1}`. The F-14B radar altimeter reads 0–5,000 feet. Highly non-linear — high resolution at low altitude, compressed at high:

| Normalized | Feet (approx) | Notes |
|---|---|---|
| 0.000 | 0 | |
| 0.10 | ~50 | |
| 0.20 | ~100 | |
| 0.30 | ~200 | |
| 0.40 | ~350 | |
| 0.50 | ~500 | |
| 0.60 | ~800 | |
| 0.70 | ~1200 | |
| 0.80 | ~2000 | |
| 0.90 | ~3500 | |
| 1.00 | ~5000 | |

> **Calibration required.** Logarithmic-like scale.

#### Angle of Attack (AOA)

Limits: `{0, 1}`. The F-14B AOA gauge reads 0–30 units:

| Normalized | AOA units (approx) | Notes |
|---|---|---|
| 0.000 | 0 | |
| 0.167 | 5 | |
| 0.333 | 10 | |
| 0.500 | 15 | On-speed (~15 units approach) |
| 0.667 | 20 | |
| 0.833 | 25 | |
| 1.000 | 30 | |

> **Likely near-linear.** Conversion: `aoa ≈ n × 30`. Validate in-game.

#### Hydraulic Pressure

Limits: `{0, 1}`. The F-14B hydraulic gauges read 0–4,000 PSI:

| Normalized | PSI (approx) | Notes |
|---|---|---|
| 0.000 | 0 | |
| 0.250 | ~1000 | |
| 0.500 | ~2000 | |
| 0.750 | ~3000 | Normal operating |
| 1.000 | ~4000 | |

> **Likely near-linear.** Conversion: `psi ≈ n × 4000`. Validate at normal operating pressure (~3000 PSI).

#### Oil Pressure

Limits: `{0, 1}`. The F-14B oil pressure gauge reads 0–100 PSI:

| Normalized | PSI (approx) | Notes |
|---|---|---|
| 0.000 | 0 | |
| 0.250 | ~25 | |
| 0.500 | ~50 | |
| 0.750 | ~75 | Normal operating |
| 1.000 | ~100 | |

> **Likely near-linear.** Conversion: `psi ≈ n × 100`.

#### Cabin Pressure

Limits: `{0, 1}`. The F-14B cabin pressure altitude gauge reads 0–50,000 feet cabin altitude (lower = more pressurized):

> **Calibration required.** Non-linear scale.

## Calibration Procedure

To build accurate LUTs for non-linear gauges:

1. **In DCS F-14B mission**: set up a controlled flight scenario (stable flight, known conditions).
2. **Read the DCS-BIOS normalized values** via Kiki trace / WebSocket while simultaneously noting what the in-cockpit gauge reads visually.
3. **Record calibration pairs**: `(x, y)` at 8–15 points per gauge, focusing on inflection points and tick marks.
    - For `{0,1}` controls, use `x = normalized`.
    - For `{-1,1}` controls, use `x = signed = normalized × 2 - 1` (so the LUT is expressed in the gauge's signed needle domain).
4. **Cross-reference with NATOPS**: F-14B NATOPS (NAVAIR 01-F14AAD-1) Section 1 contains instrument face diagrams.

5. **Update the LUT data file**: add or refine the gauge entry in the data-driven LUT contract (see below). This is the intended workflow for extending/maintaining gauge conversions without touching Rust code.

### Alternative: DCS Lua export functions

DCS exposes real-value functions that bypass gauge normalization entirely:

| Function | Returns | Notes |
|---|---|---|
| `LoGetIndicatedAirSpeed()` | IAS in m/s | Convert: `m/s × 1.944 = knots` |
| `LoGetAltitudeAboveSeaLevel()` | Altitude in meters | Can differ from barometric |
| `LoGetVerticalVelocity()` | Vertical speed in m/s | |
| `LoGetAccelerationUnits()` | G-forces (table: x, y, z) | |
| `LoGetMachNumber()` | Mach number | |
| `LoGetAngleOfAttack()` | AOA in radians | |
| `LoGetEngineInfo()` | Table with RPM, fuel flow, temp | Per-engine |

**Note:** The F-14 DCS-BIOS module does NOT use any `LoGet*` functions — it exclusively reads `dev0:get_argument_value()`. A custom export script running alongside DCS-BIOS could emit these real values over a separate channel. However, these `LoGet*` values may not exactly match what the cockpit instruments display (e.g., barometric vs. radar altitude, instrument lag, instrument errors).

## Implementation Approach

### Phase 1: Low-hanging fruit

Add extraction for values that need no calibration:

- **Direct integers**: `PLT_FUEL_LEFT_DISP`, `PLT_FUEL_RIGHT_DISP`, `PLT_FUEL_BINGO_DISP`, chaff/flare/jammer counts
- **Linear gauges**: compass heading (`n × 360`), wing sweep (`20 + n × 48`), nozzle position (`n × 100`), clock
- **Near-linear gauges** (apply simple scale, refine later): RPM (`n × 110`), AOA units (`n × 30`), hydraulic pressure (`n × 4000`), oil pressure (`n × 100`)

### Phase 2: Calibrated non-linear gauges

Build LUTs from in-game calibration:

- Airspeed indicator (highest agent value — frequently referenced)
- VSI (important for approach context)
- G-meter (important for ACM context)
- Radar altimeter (critical for low-level / carrier ops)

### Phase 3: Additional context

- TIT, fuel flow (engine monitoring)
- Cabin pressure, LOX (environmental)
- Standby ADI pitch/roll

### Decision: Data-driven LUTs (calibration-first)

We will use a **data-driven** approach for non-linear gauge conversion:

- LUTs are stored in a JSON file (one place to edit during calibration).
- Rust loads LUTs at runtime (or at startup) and performs piecewise-linear interpolation.
- Adding/refining a gauge conversion should typically be a **data-only change**.

This makes calibration repeatable (iterate on points quickly) and keeps the conversion logic consistent across all consumers.

### LUT contract (proposed)

Proposed file location:

- `contracts/f14-gauge-luts.json`

Proposed structure (illustrative; subject to adjustment once we formalize a schema):

```json
{
    "version": 1,
    "aircraft": "F-14B",
    "gauges": {
        "PLT_AIRSPEED_NEEDLE": {
            "domain": "normalized_0_1",
            "units": "kts",
            "points": [[0.0, 0.0], [0.055, 60.0], [0.11, 100.0], [0.97, 850.0]]
        },
        "PLT_VSI_NEEDLE": {
            "domain": "signed_-1_1",
            "units": "fpm",
            "points": [[-1.0, -6000.0], [-0.7, -2000.0], [0.0, 0.0], [0.7, 2000.0], [1.0, 6000.0]]
        }
    }
}
```

**Domain rules**

- `normalized_0_1`: input `x` is the Kiki `extract_normalized()` output (0.0–1.0).
- `signed_-1_1`: input `x` is `signed = normalized × 2 - 1`.

**Interpolation rules (intended)**

- Points are sorted by `x` ascending.
- For `x` between points: linear interpolation.
- For `x` outside the table: clamp to the nearest endpoint.

**Validation rules (intended)**

- At least 2 points per gauge.
- Strictly increasing `x` values (no duplicates).
- `x` values must be in-domain (`[0,1]` or `[-1,1]` depending on domain).

### Fallback behavior (until fully calibrated)

If a gauge does not have a LUT entry yet, the system may fall back to the existing rough linear conversions (where present) so features remain usable during incremental calibration.

## Gauge Inventory Reference

### Gauges with `{-1, 1}` limits (signed)

These need special handling — `extract_normalized()` returns `0.0–1.0` even when the underlying DCS argument range is `{-1, 1}`. Treat the value as a **signed needle position** (not necessarily a symmetric engineering scale):

| Control | Center meaning | Convert |
|---|---|---|
| `PLT_VSI_NEEDLE` | 0 fpm | `signed = n × 2.0 - 1.0` → LUT |
| `PLT_ACCEL_METER_NEEDLE` | ~1g | `signed = n × 2.0 - 1.0` → LUT |
| `PLT_COMP_SYNC_NEEDLE` | Synced | Signed deviation |
| `PLT_STDBYAI_PITCH` | Level | `(n × 2.0 - 1.0) × 90°` pitch |
| `PLT_STDBYAI_ROLL` | Wings level | `(n × 2.0 - 1.0) × 180°` roll |
| `PLT_ACM_TURN_IND` | Wings level | Turn rate |
| `PLT_ACM_SLIP_BALL` | Centered | Sideslip |

### Full catalog by agent relevance

**High value for agent context** (flight state awareness):

| What | Controls | Notes |
|---|---|---|
| Airspeed | `PLT_AIRSPEED_NEEDLE` | Non-linear — needs LUT |
| Altitude | `PLT_ALT_METER_10000/1000/100` | Already implemented |
| Vertical speed | `PLT_VSI_NEEDLE` | Non-linear, {-1,1} |
| Heading | `PLT_COMP_DIAL` | Linear (× 360) |
| AOA | `PLT_AOA_UNITS` + indexer lights | Near-linear (× 30) — **AOA units**, not degrees |
| G-load | `PLT_ACCEL_METER_NEEDLE` | Non-linear, {-1,1} |
| Fuel state | `PLT_FUEL_TOTAL/LEFT/RIGHT_DISP` | Already integer |
| Bingo fuel | `PLT_FUEL_BINGO_DISP` | Integer |
| Gear/flaps/hook | Already implemented | — |
| Weight on wheels | Already implemented | — |

**Medium value** (engine/systems monitoring):

| What | Controls | Notes |
|---|---|---|
| Engine RPM | `PLT_ENGINE_RPM_L/R` | Near-linear (× 110) |
| Engine TIT | `PLT_ENGINE_TIT_L/R` | Non-linear |
| Fuel flow | `PLT_ENGINE_FF_L/R` | Non-linear |
| Oil pressure | `PLT_ENGINE_OIL_PRESS_L/R` | Near-linear (× 100) |
| Nozzle position | `PLT_ENGINE_NOZZLE_L/R` | Linear (× 100) |
| AB zone | `AFTERBURNER_ZONE_LEFT/RIGHT` | Already integer |
| Hydraulics | `PLT_HYD_PRESS_COMB/FLY` | Near-linear (× 4000) |
| Wing sweep | `PLT_SWEEP_POS` | Linear (20 + n × 48) |
| Radar altitude | `PLT_RADARALTI_NEEDLE` | Non-linear — needs LUT |
| Chaff/flare count | `RIO_CMDS_*CNT_DISPLAY` | Integer |

**Low value** (specialist / rarely needed):

| What | Controls | Notes |
|---|---|---|
| Cabin pressure | `PLT_CABIN_PRESS` | Non-linear |
| LOX quantity | `PLT_LIQU_OXY_NEEDLE` | Non-linear |
| Standby ADI | `PLT_STDBYAI_PITCH/ROLL` | {-1,1} |
| Clock | `PLT_CLOCK_H/M/TS` | Linear |
| Brake pressure | `PLT_BRAKE_PRESS_L/R` | Unknown scale |
| Compass sync | `PLT_COMP_SYNC_NEEDLE` | {-1,1} deviation |

## Related Files

- [telemetry.rs](telemetry.rs) — current telemetry extraction
- [contracts/aircraft/f-14/dcs-bios-catalog.json](../../../../contracts/aircraft/f-14/dcs-bios-catalog.json) — full DCS-BIOS control catalog
- [third_party/dcs-bios/Scripts/DCS-BIOS/lib/modules/aircraft_modules/F-14.lua](../../../../third_party/dcs-bios/Scripts/DCS-BIOS/lib/modules/aircraft_modules/F-14.lua) — F-14 module definitions
- [third_party/dcs-bios/Scripts/DCS-BIOS/lib/modules/Module.lua](../../../../third_party/dcs-bios/Scripts/DCS-BIOS/lib/modules/Module.lua) — `defineFloat` / `valueConvert` / `build_gauge_from_arguments`

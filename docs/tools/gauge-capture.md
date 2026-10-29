# F-14B gauge capture

## Purpose

[capture-gauges.ps1](../../scripts/dcs/capture-gauges.ps1) records passive DCS-BIOS
packets and source-bound diagnostic readings using the production `kiki-dcs`
ingestion coordinator and reconstruction layer. It sends no cockpit commands
and changes no DCS or exporter files.
The [evidence guide](../knowledge/f14-gauge-reconstruction.md) explains current
coverage and calibration limits.

## Run

Discover the active Saved Games exporter and installed DCS path first. Use the
catalog belonging to that exporter, not an unrelated checkout. Load an F-14B
cockpit in an active mission. From the Kiki repository, using actual local paths:

```powershell
./scripts/dcs/capture-gauges.ps1 `
  -BiosRoot 'C:\Users\pilot\Saved Games\DCS\Scripts\DCS-BIOS' `
  -DcsRoot 'D:\DCS World' `
  -OutDir '.ephemeral/f14-gauges/session-01' -Seconds 30
```

The wrapper builds the `gauge_capture` Rust example offline, requiring cached
build dependencies, then listens on the existing BIOS multicast transport.
Use a new output directory for each session; existing evidence is not overwritten.
If the port cannot be bound, stop a competing diagnostic listener rather than
changing the export integration. Zero packets means no live reading was obtained.
The wrapper restores the caller's location and console encoding even if opening
or flushing the capture file fails. A failed capture does not write a completed
manifest; any partial capture remains available for diagnosis.

## Outputs

- `capture.jsonl`: timestamped raw packet hex, periodic per-output observations
  and a final packet count. Raw, export fraction, draw argument and engineering
  reading are distinct fields. Decoded counters have no export fraction.
- `manifest.json`: UTC timestamp, input and capture SHA-256 hashes, and empty
  fields for conditions, visual evidence and independent telemetry.

Both files use UTF-8 without a BOM and LF line endings, including when generated
by Windows PowerShell 5.1. Replay accepts a single initial UTF-8 BOM from older
captures and either LF or CRLF input. Preserve a capture's original bytes when
checking its recorded hash; conversion to a normalized fixture requires a new
hash. Large committed JSON fixtures under `test-data/dcs-bios/` use Git LFS;
LFS does not perform Git text normalization. Runtime mapping profiles and small
derived geometry tables remain ordinary reviewable JSON in Git.
Replay rejects malformed packet hex with a capture line number, including odd
length, non-ASCII, and invalid hexadecimal digits, rather than panicking.
Packet records require `elapsed_ms` as a nonnegative integer representable as
`u64`; timestamps must not move backward, and equal timestamps are valid.
Supplied timestamps on other records, including snapshots and the final record,
follow the same validation and preserve known trailing silence. Untimed
non-packet records add no delay and never refresh receipts. Malformed records or
timing fail with a capture line number and no successful replay report.

Replay waits each recorded interval before delivering the packet through the
runtime. It takes approximately the recorded duration plus processing overhead;
it does not compress long gaps or catch up after processing. The runtime and
world model apply their existing freshness policies. The report's `readings`
map aggregates values observed throughout the recording, so it is not proof
that those readings remain fresh at the end.

The source profile's per-output specification preserves catalog index, suffix,
type, address, mask, shift and maximum. Missing, invalid, stale or incompatible
readings have a null engineering value and a reason. Raw values can remain
available when only interpretation is incompatible. Receipt provenance expires
after two seconds without a completed protocol update, using the runtime
`SOURCE_STALE_AFTER_SECS` limit; unchanged fields remain initialized while valid delta traffic continues. This replaces the standalone
parser's former five-second capture timeout. Aircraft identity changes discard
older cockpit receipts through the production ingestion coordinator. Returning to
F-14B requires fresh completed updates; retained memory bytes cannot qualify a
reading. Completed records before the identity boundary and records incomplete
at that boundary cannot supply the new session's receipts. Completed records
after the boundary can qualify normally. Required source or catalog load errors
fail capture before a successful session is emitted.
The capture cannot identify UDP packet loss or certify visual synchronization
merely from receive timestamps.

Record aircraft variant, mode, altitude, speed, power/test state, selector and
setpoint settings alongside each observation. Add a timestamped cockpit image or
video reference and its SHA-256. Record observed displayed value/unit, uncertainty,
and which samples are reserved for validation. Store independent telemetry
separately with its own timestamps and source; the tool does not fabricate it.

## Legacy LUT tools

`kiki-cli gauge` still supports editing and evaluating configured LUTs, but its
results are labeled **unverified estimates** in human and JSON output. Its
historical point tables are not measured aircraft calibration. Its observation
path also predates receipt-aware reconstruction: do not treat its initial zeroes
as captured cockpit evidence. Use this capture tool for reconstruction work.

## Verification

Run `cargo test -p kiki-dcs --example gauge_capture` for capture receipt lifecycle,
runtime two-second expiry, startup failure and output compatibility checks. These
use synthetic protocol records and deliberately incompatible DCS sources to test receipt qualification,
not calibrated engineering readings.
Run `cargo test -p kiki-dcs --lib` for decoding and reconstruction checks.
Run `cargo test -p kiki-runtime --example replay_gauges` for offline replay input
checks, paced receipt expiry/recovery and timestamped trailing silence. Run
`./scripts/dcs/capture-gauges.test.ps1` in Windows PowerShell 5.1 and
PowerShell 7 for capture failure cleanup and UTF-8/LF serialization checks. The
PowerShell test mocks the producer; it does not exercise native-process output
decoding or live DCS transport.
Offline tests do not establish live gauge accuracy. Use the instrument acceptance
criteria in the evidence guide before changing a reading's validation status.

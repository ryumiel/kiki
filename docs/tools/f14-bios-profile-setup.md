# Prepare the F-14B reconstruction exporter

The [F-14B profile](../../contracts/aircraft/f-14/gauge-reconstruction.json)
targets DCS 2.9.30.28738, inspected default cockpit assets, and upstream DCS-BIOS
commit `85e3ba6b2e58fb9b1f7b1234b3e937db6ad47564` with three local fixes.
Installing Kiki does not install this exporter. A different installation can
correctly report unavailable readings until its sources are investigated.
See the [evidence guide](../knowledge/f14-gauge-reconstruction.md) for individual
mapping limits and the [investigation workflow](../knowledge/dcs-bios-interpretation-workflow.md)
for qualifying another version or aircraft.

## Build the exporter and catalog

Prerequisites: Git and Lua 5.1.5. Use a separate DCS-BIOS checkout, not Kiki's
existing submodule. The commands below run in PowerShell; replace the Kiki path
with your checkout. Stop if any command fails.

```powershell
$kikiRoot = 'D:\workspace\kiki'
git clone https://github.com/DCS-Skunkworks/dcs-bios.git dcs-bios-f14-kiki
Set-Location dcs-bios-f14-kiki
git checkout --detach 85e3ba6b2e58fb9b1f7b1234b3e937db6ad47564
git apply --unidiff-zero --check "$kikiRoot/scripts/dcs/f14-bios.patch"
git apply --unidiff-zero "$kikiRoot/scripts/dcs/f14-bios.patch"
lua51 ./Scripts/DCS-BIOS/test/compile/LocalCompile.lua
lua51 ./Scripts/DCS-BIOS/test/TestSuite.lua
```

The pinned upstream `BIOSConfig.lua` has `dev_mode = true`, which generates
`Scripts/DCS-BIOS/doc/json/F-14.json`. `LocalCompile.lua` mocks the simulator,
filesystem and socket interfaces; no running mission is needed. Systems naming
their Lua 5.1 executable `lua` can substitute that executable after checking
`lua -v`. Do not use Lua 5.4 for this generator.

The [patch](../../scripts/dcs/f14-bios.patch) changes the pilot clock button
argument to 1099, AUX brake pressure to 9261, and appends signed standby trim
argument 19103. Appending preserves upstream output allocation order. The patch
is derived from DCS-Skunkworks DCS-BIOS; its upstream root `LICENSE` at the pinned
revision is GNU GPL version 3. Retain upstream licensing and attribution with
the exporter. No DCS cockpit models, textures or simulator binaries are supplied.

## Install and verify

1. Close DCS. Back up the active Saved Games `DCS/Scripts/DCS-BIOS` directory
   and `Scripts/Export.lua` outside the active installation.
2. Install the generated `Scripts/DCS-BIOS` directory into the active Saved Games
   Scripts directory using the normal DCS-BIOS installation procedure. Replace
   the directory as a unit so old generated catalogs are not retained.
3. Preserve the existing Export.lua hook and other integrations. If this is a
   new installation, follow upstream's Export.lua setup. Do not replace the
   user's Export.lua with an investigation copy.
4. Reconcile local transport settings in BIOSConfig.lua with Kiki's configured
   multicast receiver. The [evidence records](../knowledge/f14-gauge-evidence.json) retain the inspected
   build label in `investigation_context.bios_version`; changing a label alone does not establish source compatibility.
5. Restart DCS into an F-14B cockpit and restart Kiki. Inspect the authenticated
   `/v1/state` response using the [API guide](../ipc/core-rio.md). Check
   `gauges.source.exporter_matches`, `aircraft_matches` and each output's status
   and reason after fresh telemetry arrives. Raw fields alone do not prove that
   a conversion is supported.

Runtime checks normalize line endings for the exporter module, helper and memory
allocation fingerprints. The profile retains SHA-256 provenance separately.
Catalog compatibility is checked against each output's address, mask, shift,
maximum and type; JSON key order is not calibration evidence. Instrument asset
mismatches withhold dependent readings. Do not edit fingerprints merely to make
the checks pass: investigate changed sources before rebinding a profile.

For a passive capture with source evidence, use the
[gauge capture tool](gauge-capture.md). Historical local captures are not shipped
test fixtures; the repository's synthetic tests can run without proprietary DCS
assets. A replay checks decoding and propagation, not physical cockpit accuracy.

## Roll back

Close DCS, restore the backed-up DCS-BIOS directory and Export.lua, and restart
the simulator and Kiki. A profile/exporter mismatch should produce unavailable
reconstructed readings rather than plausible values from an unqualified source.
Keep the original backup until the new installation is verified.

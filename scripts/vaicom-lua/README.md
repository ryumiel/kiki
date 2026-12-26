# VAICOM Lua Sources

Lua patch files extracted from [VAICOM-Community](https://github.com/Penecruz/VAICOM-Community) and embedded at compile time into the kiki patcher binary.

## Provenance

- **Upstream**: <https://github.com/Penecruz/VAICOM-Community>
- **License**: MIT (see [EULA.txt](EULA.txt))
- **Upstream revision**: recorded in [UPSTREAM_REV](UPSTREAM_REV)

## Files

| File | Purpose |
|------|---------|
| `Append.Core.*.lua` (7 files) | Patch content appended/replaced into DCS Lua scripts |

The patcher reads the vanilla game messages from a supported local DCS
installation. The [patcher CLI guide](../../docs/tools/dcs-patcher-cli.md#vaicom-lua-sources)
describes baseline verification and the local resource override. To export
terrain presets from separately acquired VAICOM resources, run the following
command with a local checkout containing the two original terrain Lua files.
Inspect the generated presets in a separate output directory.

```sh
cargo run --locked -p kiki-tools --bin terrain-preset-export -- --vaicom-path "/path/to/VAICOM-Community" --output-dir "/path/to/generated-presets"
```

## Updating from upstream

Use the sync script to check for upstream changes:

```sh
scripts/sync-vaicom-lua.sh
```

To update, copy the changed files from a local VAICOM-Community clone and update `UPSTREAM_REV`.

Preserve the radio panel's recipient check when syncing. For `KIKI` AI commands
with a positive `selectunit`, the requested ID must appear in the current
category before the panel tunes or sends. ID zero and other clients retain
VAICOM selection behavior. Rearming still opens the rearm dialog.

## Kiki lifecycle changes

Preserve these local changes when syncing upstream. UDP setup is atomic, failures
close temporary sockets, and retries are bounded while the panel is active.
Sockets open only after simulation progress, avoiding inheritance by child
processes launched during Export.lua loading. Native release stops owned resources;
module replacement revokes old callbacks before they can use replacement sockets.

Observed unit/seat changes cancel pending cockpit actions and discard stale state
collections. Guarded `Export.LoGetPlayerSeat` supplies the seat observation; the
aircraft-specific `SEAT` parameter is not a fallback. Radio transport/callbacks
survive seat-only invalidation. Real native teardown or radio socket loss remains
an explicit capture gap, with subsequent registration renewed in the same mission.

The panel uses DCS's existing JSON codec and separate state/radio connections on
the Export loopback bridge. Each callback/collection captures its registration;
state reserves one frame identity before collecting eleven chunks. Ordinary
connection IDs need no persistent panel-counter custody or native RNG. Export
relays tagged captures after ordered registration controls. Legacy UDP remains
available for existing consumers and CLI diagnostics.

Run the production-script fixtures with Lua5.1 and the target DCS JSON library:

```powershell
$env:KIKI_TEST_JSON_LIBRARY = 'D:/Program Files/Eagle Dynamics/DCS World/Scripts/JSON.lua'
lua scripts/dcs/tests/lifecycle.lua
```

The harness injects sockets/DCS APIs while using the real JSON codec. It covers
observed restart/reconnect, partial I/O, bounds, stale registrations, seat-stable
radio and immutable whole-frame state capture. It does not prove hearing/audio,
pilot acknowledgement or original opaque native callback provenance. The
[recording procedure](../../docs/tools/vaicom-live-test.md#producer-association-recording)
describes bounded native checks and accepted attribution limitations.

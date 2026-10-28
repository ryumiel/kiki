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
| `Orig.Core.gameMessages.lua` | Frozen vanilla baseline for Replace-mode gameMessages |
| `Orig.Terrain.Siani.radio.lua` | Sinai terrain radio presets (used by `terrain-preset-export`) |
| `Orig.Terrain.Kola.radio.lua` | Kola terrain radio presets (used by `terrain-preset-export`) |

## Updating from upstream

Use the sync script to check for upstream changes:

```sh
scripts/sync-vaicom-lua.sh
```

To update, copy the changed files from a local VAICOM-Community clone and update `UPSTREAM_REV`.

## Kiki lifecycle changes

Preserve the local lifecycle changes when syncing upstream. The radio panel
publishes its three sockets only after all setup succeeds. Failed attempts close
all temporary sockets and retry at most once per second while the panel is active.
Starts replace the previous GUI callback owner; native panel release stops it.
Socket creation waits until simulation time advances after initialization. This
keeps panel sockets out of child processes launched while Export.lua is loading
on Windows. An initially paused mission must advance before the first connection;
an established connection remains available while paused.
Missing mission readiness suspends processing without losing the recovery callback.
Stop, reinitialization, readiness loss, unit replacement, and a backward model-time
jump cancel pending device actions before device access and discard buffered input.
Canceled actions do not emit a completion acknowledgement.

The VAICOM Export script independently owns its sockets for each mission. It
cleans up partial startup, retries from active frame callbacks, and preserves
previous export hooks even when its own work fails. Neither integration enables
UDP address reuse to mask a surviving socket owner. Delivery uses the embedded
bundle through [dcs-patcher](../../docs/tools/dcs-patcher-cli.md).
KikiExport likewise opens its listener from `LuaExportStart`, after Export.lua
finishes loading, rather than opening an inheritable listener at file load.

Run the dependency-free lifecycle regressions from the repository root with
Lua 5.1:

```sh
lua scripts/dcs/tests/lifecycle.lua
```

The harness loads the production scripts with injected sockets and DCS APIs. It
covers startup failures, cleanup errors, callback replacement, command cancellation,
and mission restart. It also covers the KikiExport TCP lifecycle. It does not prove
live DCS callback timing or an ATC response; those require the parked aircraft and
mission-restart checks in DCS.

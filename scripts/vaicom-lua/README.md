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

# Jarvis Export Module

## Installation

1. Run the installer script (recommended):

```powershell
./scripts/install-dcs-scripts.ps1
```

2. Add the following block to your `Scripts/Export.lua`:

```lua
--[[ JARVIS BEGIN EXPORT BLOCK ]]
local lfs_status, lfs = pcall(require, 'lfs')
if lfs_status and lfs and type(lfs.writedir) == "function" then
    local exportPath = lfs.writedir() .. [[Scripts\Jarvis\Jarvis.lua]]
    local export_status, err = pcall(dofile, exportPath)
    if not export_status then
        log.write("JARVIS", log.ERROR, "Failed to execute Jarvis.lua: " .. tostring(err))
    end
else
    log.write("JARVIS", log.ERROR, "Failed to load LuaFileSystem")
end
--[[ JARVIS END EXPORT BLOCK ]]
```

## Requirements

- `JarvisHook.lua` must be installed in `Scripts/Hooks/`
- Jarvis Core must be running

# Jarvis Export Module

## Installation

1. Copy the `Jarvis` folder to `Saved Games/DCS.openbeta/Scripts/Jarvis/`

2. Add this line to your `Scripts/Export.lua`:

```lua
dofile(lfs.writedir()..[[Scripts\Jarvis\Jarvis.lua]])
```

## Requirements

- `JarvisHook.lua` must be installed in `Scripts/Hooks/`
- Jarvis Core must be running

# DCS Backups Directory Map

Versioned backups of DCS World Lua sources, managed by the `dcs-backup` CLI (`cargo run --bin dcs-backup`).

## Directory Structure

```
.jarvis-dev/dcs-backups/
├── MAP.md                              # This file
├── .lock                               # Lockfile (auto-managed, prevents concurrent ops)
└── {version}_{branch}/                 # e.g. 2.9.24.20232_openbeta
    ├── original/                       # DCS Scripts — pre-VAICOM state
    │   ├── Scripts/                    # Complete copy of {DCS_ROOT}/Scripts/
    │   └── backup_meta.json
    ├── patched/                        # DCS Scripts — post-VAICOM state
    │   ├── Scripts/
    │   └── backup_meta.json
    ├── saved-games/                    # Saved Games Scripts (user-space)
    │   ├── Scripts/                    # Copy of %USERPROFILE%/Saved Games/DCS.openbeta/Scripts/
    │   └── backup_meta.json
    └── f14-module/                     # F-14 aircraft module (Lua only)
        ├── entry.lua                   # Module entry point
        ├── Cockpit/                    # Cockpit bindings and device definitions
        │   ├── clickabledata.lua       # Clickable cockpit element definitions
        │   ├── command_defs.lua        # Command ID constants
        │   ├── devices.lua             # Device ID enumerations
        │   ├── device_init.lua         # Device initialization
        │   ├── proxy_device.lua        # Proxy device routing
        │   └── Scripts/               # Per-system device scripts
        │       ├── ICS/               # Intercommunications
        │       ├── UHF_Radio/         # UHF radio device
        │       ├── VHF_Radio/         # VHF radio device
        │       ├── JesterAI/          # Jester AI RIO logic
        │       ├── Radar/             # AWG-9 radar
        │       ├── NAV/               # Navigation systems
        │       └── ...                # ~25 subsystem directories
        ├── Input/                      # Input binding definitions (joystick/keyboard)
        ├── Entry/                      # Module registration
        ├── VOIP_Radios/               # Radio frequency/channel definitions
        ├── Options/                    # Module options
        └── backup_meta.json
```

## Backup Sources

| Source | CLI Command | State | What It Captures |
|--------|------------|-------|-----------------|
| DCS Scripts | `dcs-backup backup` | `original` / `patched` / `unknown` | `{DCS_ROOT}/Scripts/` — core game Lua scripts |
| Saved Games | `dcs-backup backup-saved-games` | `snapshot` | `%USERPROFILE%/Saved Games/DCS.openbeta/Scripts/` — Export.lua hooks, VAICOM patches |
| F-14 Module | `dcs-backup backup-f14` | `snapshot` | `{DCS_ROOT}/Mods/aircraft/F14/` — Lua files only (no textures/models/DLLs) |
| All | `dcs-backup backup-all` | mixed | Runs all three in sequence, skips existing |

## Metadata Format (`backup_meta.json`)

```json
{
  "version": "2.9.24.20232",
  "branch": "openbeta",
  "state": "patched",
  "timestamp": "1740000000Z",
  "file_count": 487,
  "total_size_bytes": 2453678,
  "source_path": "C:\\Program Files\\Eagle Dynamics\\DCS World OpenBeta",
  "source_type": "dcs-scripts"
}
```

- `source_type`: `"dcs-scripts"` | `"saved-games"` | `"f14-module"` (empty string in legacy backups)
- `state`: `"original"` / `"patched"` for DCS Scripts; `"snapshot"` for Saved Games and F-14

## Key F-14 Files for Jarvis

| File | Purpose |
|------|---------|
| `Cockpit/command_defs.lua` | Command ID constants for cockpit interactions |
| `Cockpit/devices.lua` | Device ID enumerations (radios, instruments) |
| `Cockpit/clickabledata.lua` | Clickable cockpit element → command mappings |
| `Cockpit/Scripts/UHF_Radio/` | UHF radio device logic and frequency tables |
| `Cockpit/Scripts/VHF_Radio/` | VHF radio device logic |
| `Cockpit/Scripts/ICS/` | Intercom system |
| `Cockpit/Scripts/JesterAI/` | Jester AI RIO automation scripts |
| `VOIP_Radios/` | Radio channel/frequency definitions |
| `Input/` | Joystick/keyboard binding definitions |

## CLI Reference

See [docs/tools/dcs-backup-cli.md](../../docs/tools/dcs-backup-cli.md) for full CLI documentation.

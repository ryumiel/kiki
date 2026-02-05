# vaicom-patcher CLI

The `vaicom-patcher` binary applies VAICOM Lua patches persistently to DCS without requiring the VAICOM Pro App to be running.

## Prerequisites

1. **VAICOM-Community source is available as a submodule:**
   ```
   third_party/VAICOM-Community/
   ```
   
   > **Note**: The VAICOM-Community repository is included as a git submodule. If not initialized, run:
   > ```powershell
   > git submodule update --init --recursive
   > ```

2. **DCS World must NOT be running when patching**

## Usage

### Check Status

```powershell
cargo run -p jarvis-utils --bin vaicom-patcher -- status
```

Output shows whether DCS is currently patched or vanilla.

### Apply Patches (Persistent)

```powershell
cargo run -p jarvis-utils --bin vaicom-patcher -- apply
```

Patches DCS scripts. Patches remain active even after DCS restart until explicitly reverted.

### Revert to Vanilla

```powershell
cargo run -p jarvis-utils --bin vaicom-patcher -- revert
```

Restores original DCS scripts.

### Dry Run

Preview what would happen without modifying files:

```powershell
cargo run -p jarvis-utils --bin vaicom-patcher -- --dry-run apply
cargo run -p jarvis-utils --bin vaicom-patcher -- --dry-run revert
```

### Custom Paths

Override auto-detected paths (the patcher auto-detects `third_party/VAICOM-Community` by default):

```powershell
cargo run -p jarvis-utils --bin vaicom-patcher -- -v `
  --dcs-root "C:\Program Files\Eagle Dynamics\DCS World OpenBeta" `
  --saved-games "C:\Users\ryumi\Saved Games\DCS.openbeta" `
  --vaicom-source "third_party\VAICOM-Community" `
  apply
```

## Files Patched

| File | Location | Operation |
|------|----------|-----------|
| RadioCommandDialogsPanel.lua | DCS Root | Append |
| TabSheetBar.lua | DCS Root | Append |
| speech.lua | DCS Root | Append |
| common.lua | DCS Root | Append |
| gameMessages.lua | DCS Root | Replace |
| Export.lua | Saved Games | Replace |
| VAICOMPRO.export.lua | Saved Games | Replace |

## Workflow for Testing

1. Close DCS and VAICOM Pro App
2. Run `cargo run -p jarvis-utils --bin vaicom-patcher -- apply` to patch DCS persistently
3. Start DCS (patches remain active)
4. Run `cargo run -p jarvis-utils --bin vaicom-live-test` - naval-aviation-core can now communicate with DCS directly
5. When done testing, run `cargo run -p jarvis-utils --bin vaicom-patcher -- revert` to restore vanilla DCS

## CLI Reference

```
vaicom-patcher [OPTIONS] <COMMAND>

Commands:
  status    Check current patch status
  apply     Apply VAICOM patches to DCS
  revert    Revert DCS to vanilla state

Options:
  --dcs-root <PATH>       DCS installation path (auto-detected)
  --saved-games <PATH>    DCS Saved Games path (auto-detected)
  --vaicom-source <PATH>  VAICOM-Community repo path (auto-detected)
  --dry-run               Preview changes without modifying files
  -v, --verbose           Verbose output
  -h, --help              Print help
  -V, --version           Print version
```

## Verification

Check if scripts are patched:
```powershell
Select-String -Path "C:\Program Files\Eagle Dynamics\DCS World OpenBeta\Scripts\UI\RadioCommandDialogPanel\RadioCommandDialogsPanel.lua" -Pattern "vaicom"
```

If output shows matches, DCS is patched. No output means vanilla.

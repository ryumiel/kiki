# Draft: DCS Script Installation Helpers

## Requirements (confirmed)
- Create `install-dcs-scripts.ps1` to copy Lua scripts
- Use safer "Export Block" pattern in documentation (matching VAICOM style)
- Rename/organize scripts: `JarvisHook.lua` (Hooks) and `Jarvis/Jarvis.lua` (Export) [Already done in previous turns, just need to support installation]

## Technical Decisions
- **Script Language**: PowerShell (Windows native)
- **Detection**: Check standard paths (`%USERPROFILE%\Saved Games\DCS`, `...\DCS.openbeta`)
- **Action**: Copy files, create directories if missing
- **Safety**: Do NOT auto-edit `Export.lua` (risk of breaking existing mods). Print instructions instead.

## Open Questions
- Auto-detection logic preference?
- Support for multiple DCS instances?

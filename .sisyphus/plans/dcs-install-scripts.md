# {Plan Title}

## Context

### Original Request
User requested a script to help test the new dual-script architecture by copying `JarvisHook.lua` and `Jarvis/Jarvis.lua` to the destination directory. Also requested using the safer VAICOM-style export block convention.

### Interview Summary
**Key Discussions**:
- **Script Purpose**: Automate installation of Lua scripts to DCS Saved Games.
- **Safety**: Do NOT programmatically edit `Export.lua`. Only copy files.
- **Convention**: Adopt VAICOM-style `Export.lua` block pattern.
- **Detection**: Auto-detect DCS folders (`DCS`, `DCS.openbeta`) but allow overrides.

**Metis Review Findings**:
- **Risks**: Overwriting existing user edits, non-standard Saved Games paths (OneDrive), partial installs.
- **Recommendations**:
    - Add overwrite safeguards (prompt or backup).
    - Support custom Saved Games path via parameter.
    - Handle multiple DCS instances.
    - Print clear post-install instructions.

---

## Work Objectives

### Core Objective
Create a PowerShell installation script and update documentation to support the new dual-script architecture with safer Export block integration.

### Concrete Deliverables
- `scripts/install-dcs-scripts.ps1`: PowerShell script for installation.
- `scripts/dcs/Jarvis/README.md`: Updated documentation with VAICOM-style export block.

### Definition of Done
- [x] Script successfully copies files to detected DCS instances.
- [x] Script handles missing directories by creating them.
- [x] Script prints clear instructions for `Export.lua` modification.
- [x] Documentation reflects the new export block pattern.

### Must Have
- [x] Auto-detection of `Saved Games\DCS` and `Saved Games\DCS.openbeta`.
- [x] Overwrite warning/backup mechanism (or simple confirmation).
- [x] Clear console output for next steps.

### Must NOT Have
- [x] Automatic editing of `Export.lua`.

---

## Verification Strategy

### Manual Execution Verification
**For PowerShell Script:**
- [x] Run: `powershell -ExecutionPolicy Bypass -File .\scripts\install-dcs-scripts.ps1`
- [x] Verify: Script detects DCS folders.
- [x] Verify: Script copies `JarvisHook.lua` to `Scripts/Hooks/`.
- [x] Verify: Script copies `Jarvis/` folder to `Scripts/Jarvis/`.
- [x] Verify: Script outputs the `Export.lua` block code.

---

## Task Flow

```
1. Create Install Script → 2. Update Documentation
```

## TODOs

- [x] 1. Create `scripts/install-dcs-scripts.ps1`
  **What to do**:
  - Implement auto-detection of `DCS` and `DCS.openbeta`.
  - Accept optional `-Path` parameter for custom Saved Games location.
  - Check for existence of source files.
  - Loop through targets:
    - Create `Scripts/Hooks` and `Scripts/Jarvis` if missing.
    - Copy `JarvisHook.lua` to `Scripts/Hooks/`.
    - Copy `Jarvis/` content to `Scripts/Jarvis/`.
  - Print the VAICOM-style export block to console.

  **References**:
  - Source: `scripts/dcs/JarvisHook.lua`
  - Source: `scripts/dcs/Jarvis/`

- [x] 2. Update `scripts/dcs/Jarvis/README.md`
  **What to do**:
  - Update "Installation" section to reference the new script.
  - Replace the one-line `dofile` example with the safer block pattern.

  **References**:
  - Pattern: User provided VAICOM example.

---

## Success Criteria

### Final Checklist
- [x] `install-dcs-scripts.ps1` exists and works.
- [x] `README.md` shows the safe export block.

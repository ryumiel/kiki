# Agent Instructions

## Overview

- This repo contains a Rust core (`core/`), a Node/TypeScript agent (`agent-service/`), desktop overlay (`desktop-overlay/`), and shared contracts (`shared/`).
- Keep automation allowlisted and explainable.

## Conventions

- Prefer small, focused commits and scoped changes.
- Use Conventional Commits with a detailed description.
- Commit titles should be <= 70 chars; body lines <= 90 chars.
- Match existing formatting and style in each subproject.
- Avoid adding unrelated dependencies.
- Update relevant documentation when making significant changes.

## Documentation Structure

```
docs/
├── README.md              # Navigation index
├── getting-started.md     # Setup and prerequisites
├── Architecture.md        # System design (living doc)
├── design/                # Feature design docs (per-phase)
│   └── *.md               # Created before major feature implementation
├── specs/                 # Technical specifications
│   └── comms-intents.md   # Comm intent + checklist specs
├── roadmap/               # Post-MVP development plans
│   ├── README.md          # Phase overview
│   └── phase-*.md         # Individual phase design docs
└── archive/               # Historical reference
    ├── ProjectOverview.md # Original requirements
    └── ImplementationPlan.md # MVP phase tracking
```

### Documentation Conventions

- Keep `docs/Architecture.md` as the living system design document
- Create `docs/design/*.md` for each major feature before implementation
- Update `docs/roadmap/README.md` when phases are completed
- Archive completed planning docs to `docs/archive/`

## Common Commands

- Rust build: `cargo build`
- Agent install: `npm install` (in `agent-service/`)
- Agent dev: `npm run dev` (in `agent-service/`)

## Windows Toolchain Notes

- Rust builds use `rust-lld` linker (configured in `.cargo/config.toml`)
- No VS Dev Shell required - `cargo build` works from any terminal
- IPC smoke test script: `scripts/run-ipc-smoke.ps1`

**Fallback**: If rust-lld fails (rare), use VS Developer PowerShell:
```powershell
# Launch VS Dev Shell, then run cargo
& "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" -latest -property installationPath | % { & "$_\Common7\Tools\Launch-VsDevShell.ps1" -Arch amd64 }
cargo build
```

## Troubleshooting

### "Address in use" error

If you encounter "Address in use" errors when starting the Core or Agent Service, it means a zombie process is still holding the port. Use the following commands in PowerShell to kill them:

```powershell
taskkill /F /IM naval-aviation-core.exe
taskkill /F /IM bun.exe
```

### VAICOM PRO Integration (Primary)

**VAICOM PRO** is the primary integration method for DCS communication automation.

- **Version**: Verified for 3.0.8.1+
- **Ports**: 33491 (commands), 33492 (state), 44111 (events)
- **Features**: Comm menu automation, Jester AIRIO control, message interception
- **Location**: `core/src/vaicom/`

See [VAICOM Integration Docs](docs/vaicom/README.md) for comprehensive documentation including:
- [Protocol & Ports](docs/vaicom/architecture/protocol-and-ports.md)
- [Dynamic Patching](docs/vaicom/architecture/dynamic-patching.md)
- [vaicom-patcher CLI](docs/vaicom/tools/vaicom-patcher-cli.md)
- [Live Test Guide](docs/vaicom/testing/live-test-guide.md)

### Legacy DCS Hook (Alternative)

For non-VAICOM users, the legacy Lua hook approach is preserved in:
- `%USERPROFILE%\Saved Games\DCS\Scripts\Hooks\JarvisHook.lua`
- `scripts/dcs/deprecated/`

**Note**: The `timer` API is not available in the GameGUI environment.
Use `socket.gettime()` for timestamps instead.

## Third-Party Reference Code

The following external projects are available as submodules in `third_party/` for reference:

| Project | Location | Purpose |
|---------|----------|---------|
| **VAICOM-Community** | `third_party/VAICOM-Community/` | VAICOM Pro source code for protocol analysis, Lua scripts, and AIRIO integration |
| **dcs-bios** | `third_party/dcs-bios/` | DCS-BIOS protocol documentation, Lua modules, and address definitions |

**Usage**: When implementing VAICOM or DCS-BIOS features, consult the local source code instead of external GitHub repositories:
- VAICOM Lua scripts: `third_party/VAICOM-Community/VAICOM/Resources/Files/`
- VAICOM protocol handlers: `third_party/VAICOM-Community/VAICOM/Server/`
- DCS-BIOS module definitions: `third_party/dcs-bios/Scripts/DCS-BIOS/lib/modules/`
- DCS-BIOS documentation: `third_party/dcs-bios/Scripts/DCS-BIOS/doc/`

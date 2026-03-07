# Desktop Development

> Status: active
> Scope: local development, tests, and code locations

## Local development

Canonical setup and environment prereqs are in [../getting-started.md](../getting-started.md).

From repository root:

```powershell
# Install frontend dependencies
cd desktop && npm install

# Run in development mode (from repo root)
cargo tauri dev
```

## Build and test

```powershell
# Build installer (from repo root)
cargo tauri build

# E2E tests (from desktop/)
cd desktop
npm run test:e2e
```

Additional workspace verification commands are centralized in [../getting-started.md](../getting-started.md#verification).

## Key code locations

- Frontend app and tabs: `desktop/src/`
- Tauri backend commands: `crates/kiki-desktop/src/commands/`
- Audio subsystem: `crates/kiki-desktop/src/audio/`
- PTT subsystem: `crates/kiki-desktop/src/ptt/`
- Process supervisor: `crates/kiki-runtime/src/supervisor/`

## Design references

- Launcher overview entry: [../jarvis-launcher.md](../jarvis-launcher.md)
- Audio bridge protocol: [../ipc/launcher-agent-audio.md](../ipc/launcher-agent-audio.md)
- Architecture overview: [../arch/overview.md](../arch/overview.md)

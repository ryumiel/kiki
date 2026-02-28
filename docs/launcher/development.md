# Launcher Development

> Status: active
> Scope: local development, tests, and code locations

## Local development

Canonical setup and environment prereqs are in [../getting-started.md](../getting-started.md).

From repository root:

```powershell
cd launcher
npm install
npm run tauri dev
```

## Build and test

```powershell
cd launcher
npm run tauri build
npm run test:e2e
```

Additional workspace verification commands are centralized in [../getting-started.md](../getting-started.md#verification).

## Key code locations

- Frontend app and tabs: `launcher/src/`
- Tauri backend commands: `src/ui-desktop/commands/`
- Audio subsystem: `src/ui-desktop/audio/`
- PTT subsystem: `src/ui-desktop/ptt/`
- Process supervisor: `src/ui-desktop/supervisor/`

## Design references

- Launcher overview entry: [../jarvis-launcher.md](../jarvis-launcher.md)
- Audio bridge protocol: [../ipc/launcher-agent-audio.md](../ipc/launcher-agent-audio.md)
- Architecture overview: [../arch/overview.md](../arch/overview.md)

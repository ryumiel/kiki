# Launcher Operations

> Status: active
> Scope: runtime behavior and troubleshooting pointers

## Runtime responsibilities

- Starts and supervises launcher-owned processes.
- Coordinates PTT input and channel-aware routing context.
- Publishes desktop overlay state and optional VR shared-memory state.
- Persists user settings and device selections.

## Operational checks

- System bring-up and mode selection: [../getting-started.md](../getting-started.md#running-the-system)
- Verification checklist: [../getting-started.md](../getting-started.md#verification)
- IPC smoke test command location: [../getting-started.md](../getting-started.md#verification)

## Troubleshooting

- Port/process conflicts: [../getting-started.md](../getting-started.md#troubleshooting)
- Audio bridge troubleshooting: [../ipc/launcher-agent-audio.md](../ipc/launcher-agent-audio.md#failure-modes)
- VAICOM integration troubleshooting: [../vaicom/README.md](../vaicom/README.md)

## Historical deep detail

- Legacy full launcher operations detail: [_legacy-jarvis-launcher-full.md](_legacy-jarvis-launcher-full.md)

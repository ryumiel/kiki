# Launcher Overview

> Status: active
> Scope: architecture and feature boundaries

## Purpose

Jarvis Launcher is the desktop control surface for audio capture, PTT channeling, service lifecycle, and local UX around the Core runtime.

## Architecture summary

- Tauri shell with React frontend under `launcher/src/`
- Desktop runtime integration under `src/ui-desktop/`
- Core logic executed through embedded Rust Core library
- Agent Service integration over WebSocket audio stream

## Feature areas

- Audio & PTT controls and device management
- Process orchestration and crash-safe cleanup
- DCS path detection and script install workflow
- Intent testing panel and telemetry/state inspection

## Canonical links

- System runbook: [../getting-started.md](../getting-started.md#running-the-system)
- Launcher development: [development.md](development.md)
- Launcher operations: [operations.md](operations.md)
- IPC audio bridge behavior: [../ipc/launcher-agent-audio.md](../ipc/launcher-agent-audio.md)

## Legacy reference

- Full historical launcher doc: [_legacy-jarvis-launcher-full.md](_legacy-jarvis-launcher-full.md)

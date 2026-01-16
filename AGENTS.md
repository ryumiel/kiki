# Agent Instructions

## Overview

- This repo contains a Rust core (`core/`), a Node/TypeScript agent (`agent-service/`), and shared contracts (`shared/`).
- Keep automation allowlisted and explainable.

## Conventions

- Prefer small, focused commits and scoped changes.
- Use Conventional Commits with a detailed description.
- Commit titles should be <= 70 chars; body lines <= 90 chars.
- Match existing formatting and style in each subproject.
- Avoid adding unrelated dependencies.
- Keep `docs/ImplementationPlan.md` updated with progress.

## Common Commands

- Rust build: `cargo build`
- Agent install: `npm install` (in `agent-service/`)
- Agent dev: `npm run dev` (in `agent-service/`)

## Windows Toolchain Notes

- Use VS Dev Shell for Rust builds to avoid Git `link.exe`.
- Locate VS with `vswhere` and launch:
  - `$vsPath = & "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products * -requires Microsoft.Component.MSBuild -property installationPath`
  - `& "$vsPath\Common7\Tools\Launch-VsDevShell.ps1" -Arch amd64 -HostArch amd64 -SkipAutomaticLocation`
- IPC smoke test script: `scripts/run-ipc-smoke.ps1`

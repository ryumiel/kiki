# Mock pkg-config for Tauri Cross-Compilation

This directory contains mock pkg-config files to satisfy Tauri CLI's dependency checks when cross-compiling from Linux to Windows.

## Why This Exists

When running `tauri build --target x86_64-pc-windows-msvc` from Linux/WSL:
- Tauri CLI runs on the **host platform** (Linux)
- It checks for Linux system dependencies even when targeting Windows
- `appindicator3` is a Linux system tray library (not needed for Windows)
- Without this mock file, the build fails with "Can't detect any appindicator library"

## Usage

Set `PKG_CONFIG_PATH` when building:

```bash
PKG_CONFIG_PATH=.pkg-config npm run tauri build -- --target x86_64-pc-windows-msvc
```

Or add to your shell profile:

```bash
export PKG_CONFIG_PATH=/path/to/jarvis/.pkg-config:$PKG_CONFIG_PATH
```

## Files

- `appindicator3-0.1.pc` - Mock pkg-config file for GTK application indicators

## Note

This is a **workaround** for cross-compilation. The actual Windows build does not use these libraries.

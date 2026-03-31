# OpenXR Layer (`openxr-layer`)

OpenXR implicit API layer for Kiki VR overlays.

## What this module does

`openxr-layer` is a Windows C++/CMake DLL that:

- Reads overlay atlas + layout data from shared memory (`Local\\KikiVROverlay`)
- Injects overlay quads into `xrEndFrame`
- Applies app filtering so overlay rendering is limited to target XR applications

This module is the shared-memory consumer in the VR pipeline:

`Core/Launcher -> kiki-vr -> vr-compositor (producer) -> openxr-layer (consumer)`

## Build

From this directory:

```powershell
cmake --preset default
cmake --build --preset release
```

Output DLL:

- `build/Release/KikiVROverlay.dll`

## Test

The module includes a CTest smoke test target (`shmem_smoke`):

```powershell
cmake --build --preset release --target shmem_smoke
ctest --preset release --output-on-failure
```

## Install / Toggle / Uninstall (Windows)

Run these commands from the `openxr-layer` directory. No admin privileges required.

PowerShell scripts are provided in [scripts/](scripts/):

- Install and register layer: `./scripts/install.ps1`
- Enable/disable registration: `./scripts/toggle.ps1 -Enable` or `-Disable`
- Unregister (and optionally remove manifest): `./scripts/uninstall.ps1 [-RemoveFiles]`

```powershell
./scripts/install.ps1
./scripts/toggle.ps1 -Enable
./scripts/toggle.ps1 -Disable
./scripts/uninstall.ps1
./scripts/uninstall.ps1 -RemoveFiles
```

The scripts register the layer from the local build tree (`build/Release/`).
The manifest is copied next to the DLL so the relative `library_path` resolves correctly.

Registry location used by the scripts:

- `HKCU:\SOFTWARE\Khronos\OpenXR\1\ApiLayers\Implicit`

## Related docs

- SHM protocol contract: [../contracts/vr-overlay-shmem.schema.json](../contracts/vr-overlay-shmem.schema.json)
- SHM IPC prose: [../docs/ipc/vr-overlay-shmem.md](../docs/ipc/vr-overlay-shmem.md)
- VR compositor producer: [../crates/kiki-vr-compositor/README.md](../crates/kiki-vr-compositor/README.md)
- VR runtime wrapper (`kiki-vr`): [../crates/kiki-vr/README.md](../crates/kiki-vr/README.md)
- System architecture overview: [../docs/arch/overview.md](../docs/arch/overview.md)

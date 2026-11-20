# OpenXR Layer (`openxr-layer`)

OpenXR implicit API layer for Kiki VR overlays.

## What this module does

`openxr-layer` is a Windows C++/CMake DLL that:

- Reads overlay atlas + layout data from shared memory (`Local\\KikiVROverlay`)
- Injects overlay quads into `xrEndFrame`
- Applies app filtering so overlay rendering is limited to target XR applications

The loader-facing `xrCreateApiLayerInstance` callback evaluates the existing
case-insensitive DCS application-name or executable-basename filter before
session setup. It does not rely on a separate intercepted `xrCreateInstance`
call. The session still requires a D3D11 binding.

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

CTest covers shared-memory reading, quad math and loader-facing app activation:

```powershell
cmake --build --preset release --target shmem_smoke quad_math_test app_activation_test
ctest --preset release --output-on-failure
```

`app_activation_test` uses downstream function stubs and a DCS-prefixed test
executable with a nonmatching application name. It checks the real creation
callback and existing Windows executable fallback without starting an OpenXR
runtime. These focused tests do not establish visible overlay composition or
physical-headset acceptance.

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

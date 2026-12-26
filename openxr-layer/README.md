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

Cylinder slices keep their existing positions and atlas rectangles. Their
OpenXR front normals point inward toward the cylinder axis, so off-center
widgets face the viewer rather than turning edge-on.

## Swapchain color and upload

The layer chooses the first advertised format it supports: RGBA8 or BGRA8,
with either sRGB or UNORM encoding. Unsupported lists retain host forwarding
without overlay setup. The runtime/API-layer chain determines the available
formats; one SteamVR configuration does not establish support for every chain.

The current Windows producer publishes encoded, premultiplied RGBA pixels.
The consumer recovers straight RGB before color conversion, preserves alpha,
and swaps red/blue only for a BGRA destination. sRGB swapchains receive encoded
RGB; legacy UNORM swapchains receive linear RGB. Quads declare unpremultiplied
alpha so the runtime blends in linear space. The CPU upload copies packed bytes
without an additional shader/view gamma conversion. Shared-memory layout and
protocol version are unchanged.

## Build

From this directory:

```powershell
cmake --preset default
cmake --build --preset release
```

Output DLL:

- `build/Release/KikiVROverlay.dll`

## Test

CTest covers shared-memory reading, quad math, loader-facing activation and atlas upload:

```powershell
cmake --build --preset release --target shmem_smoke quad_math_test app_activation_test atlas_upload_test overlay_renderer_test
ctest --preset release --output-on-failure
```

`overlay_renderer_test` reads back a D3D11 WARP texture and checks the submitted
quads against it. The renderer uses one validated snapshot per render and marks
its session and frame reference as applied only after releasing the uploaded
image and building quads with that snapshot's dimensions and layout. A failed
upload skips the overlay and leaves the frame eligible for retry. The test
publishes during release and injects acquire, wait and release failures.

`app_activation_test` uses downstream function stubs and a DCS-prefixed test
executable with a nonmatching application name. It checks the real creation
callback and existing Windows executable fallback without starting an OpenXR
runtime. These focused tests do not establish visible overlay composition or
physical-headset acceptance.

`atlas_upload_test` covers the observed sRGB-only format list, legacy formats,
runtime preference, unsupported formats, RGBA/BGRA channel order, source stride,
transparent/partial/opaque alpha and known color conversions. Producer tests in
`kiki-vr-compositor` cover native Direct2D bytes and native/headless shape
composition. These checks do not replace actual changing quads in SteamVR.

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

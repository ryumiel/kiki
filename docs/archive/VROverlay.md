# Design: VR Overlay

> **Status:** Superseded by OpenXR API Layer (see `vr-compositor/` and `openxr-layer/`)
> **Priority:** LOW (post-MVP)
> **Component:** `jarvis-vr/src/`, `openxr-layer/` (C++ OpenXR API layer)
>
> The SteamVR/OpenVR approach documented below is superseded. See `vr-compositor/` and `openxr-layer/` for the current OpenXR implementation.

## Problem

Jarvis needs to display overlay content (subtitles, comm cards, checklists) inside VR when using DCS World with a headset. The desktop overlay (Electron/Tauri) is invisible in VR immersive mode.

## Research Summary (2025-02)

### Approaches Evaluated

| Approach | Result | Blocker |
|----------|--------|---------|
| `openvr` crate | ❌ No overlay API | Crate only has system/compositor, not IVROverlay |
| `ovr_overlay` crate | ❌ Build fails | autocxx parsing error with LLVM 21 |
| `openvr-sys2` crate | ❌ Build fails | autocxx panic on `_Float16` type (LLVM 21 incompatibility) |
| OpenXR companion app | ❌ Not viable | Cannot inject layers into another app's session |
| **OpenXR API Layer** | ✅ Viable | Requires C++ implementation |

### Root Cause: LLVM 21 + autocxx Incompatibility

All Rust OpenVR overlay crates use `autocxx` for C++ bindings. LLVM 21.x (Scoop default) introduces `_Complex _Float16` types that autocxx cannot parse. This is a known issue affecting LLVM 16+.

**Workarounds:**
- Install LLVM 15 or earlier (manual download from releases.llvm.org)
- Wait for autocxx to add LLVM 21 support
- Use C++ instead (recommended for OpenXR layer approach)

### OpenXR API Layer Approach (Recommended)

Based on analysis of [OpenKneeboard](https://github.com/OpenKneeboard/OpenKneeboard) and [OpenXR-Layer-Template](https://github.com/mbucchia/OpenXR-Layer-Template):

**How it works:**
1. Implement an implicit OpenXR API layer (C++ DLL)
2. Register in Windows OpenXR registry
3. Layer intercepts `xrEndFrame()` calls from DCS
4. Inject `XrCompositionLayerQuad` with overlay content
5. Forward modified frame to runtime

**Why OpenXR (not OpenVR):**
- OpenXR is the modern standard, supported by all runtimes
- OpenVR overlay API requires SteamVR-specific code
- OpenKneeboard proves the pattern works for DCS

## Recommended Architecture

For details on the layout engine used by this architecture, see [VR Widget Zone Layout](../../crates/kiki-vr/vr-widget-zone-layout.md).

```

┌─────────────────────────────────────────────────────────────────┐
│                    Windows System                                │
│                                                                  │
│  ┌──────────────────┐         Shared Memory        ┌──────────┐ │
│  │  Jarvis Launcher │  ─────────────────────────▶  │  OpenXR  │ │
│  │  (Tauri/Rust)    │    OverlayPayload (JSON)     │  Layer   │ │
│  │                  │                              │  (C++ DLL)│ │
│  │  - Voice/LLM     │                              │           │ │
│  │  - Telemetry     │                              │  Injects: │ │
│  │  - State mgmt    │                              │  xrEndFrame│ │
│  └──────────────────┘                              │  → Quad   │ │
│                                                    │    Layer  │ │
│                                                    └─────┬─────┘ │
│                                                          │       │
│  ┌───────────────────────────────────────────────────────▼────┐ │
│  │                       DCS World                            │ │
│  │                    (OpenXR Session)                        │ │
│  │                                                            │ │
│  │  [Game Scene] + [Injected Overlay Quad]                   │ │
│  └────────────────────────────────────────────────────────────┘ │
└─────────────────────────────────────────────────────────────────┘
```

### Components

1. **Jarvis Launcher (Rust/Tauri)** - existing
   - Produces overlay payloads (subtitle, comm_card, checklist, warning)
   - Writes latest state to shared memory
   - No VR-specific code needed

2. **OpenXR API Layer (C++ DLL)** - new
   - Implicit layer registered in Windows OpenXR registry
   - Intercepts `xrEndFrame()` 
   - Reads overlay state from shared memory (non-blocking)
   - Renders text via DirectWrite/Direct2D
   - Injects `XrCompositionLayerQuad` into frame
   - App-name gating: only activates for DCS

3. **Shared Memory (IPC)**
   - Simple "latest state" blob
   - One writer (Jarvis), one reader (layer)
   - Monotonically increasing sequence number
   - Non-blocking reads in layer

### Layer Implementation Details

**Intercepted Functions:**
- `xrGetInstanceProcAddr` - to wrap other functions
- `xrCreateInstance` - to identify app name
- `xrCreateSession` - to get graphics binding
- `xrEndFrame` - to inject overlay layer

**Layer Manifest (JSON):**
```json
{
  "file_format_version": "1.0.0",
  "layer_name": "XR_APILAYER_JARVIS_overlay",
  "library_path": ".\\JarvisVROverlay.dll",
  "api_version": "1.0",
  "functions": {
    "xrNegotiateLoaderApiLayerInterface": "Jarvis_xrNegotiateLoaderApiLayerInterface"
  }
}
```

**Registry Location:**
```
HKEY_LOCAL_MACHINE\SOFTWARE\Khronos\OpenXR\1\ApiLayers\Implicit
```

## Implementation Plan

### Phase 1: C++ OpenXR Layer (MVP)
- [ ] Clone OpenXR-Layer-Template
- [ ] Implement app-name gating (DCS only)
- [ ] Implement shared memory reader
- [ ] Render simple text overlay (DirectWrite/D2D)
- [ ] Inject XrCompositionLayerQuad at xrEndFrame
- [ ] D3D11 only (covers most DCS VR users)
- **Effort:** 1-2 days

### Phase 2: Rust IPC Integration
- [ ] Add shared memory module to launcher
- [ ] Serialize OverlayPayload to SHM on update
- [ ] Add VR overlay enable/disable commands
- **Effort:** 0.5 day

### Phase 3: Install/Uninstall
- [ ] Create JSON layer manifest
- [ ] PowerShell script for registry registration
- [ ] Kill switch (registry flag or env var)
- [ ] Installer integration
- **Effort:** 0.5 day

### Phase 4: Polish
- [ ] Multiple overlay types (subtitle, comm card, checklist)
- [ ] Positioning relative to headset
- [ ] Transparency and blending
- [ ] D3D12/Vulkan support (if needed)
- **Effort:** 1-2 days

## Current State

The VR overlay system is **fully implemented** via the OpenXR API layer approach:
- VR runtime extracted to standalone `jarvis-vr/` crate (`VrOverlayHandle`, `VrOverlay`, `VrBridge`)
- Atlas rendering and shared memory in `vr-compositor/`
- OpenXR implicit API layer in `openxr-layer/` (C++)
- The original SteamVR/OpenVR stubs have been removed

## Technical References

### OpenKneeboard (reference implementation)
- GitHub: [OpenKneeboard](https://github.com/OpenKneeboard/OpenKneeboard)
- OpenXR layer: `src/injectables/OpenXRKneeboard.cpp`
- Shared memory: `src/lib/include/OpenKneeboard/SHM.hpp`
- Layer manifest: `src/injectables/OpenKneeboard-OpenXR.in.json`

### OpenXR-Layer-Template
- GitHub: [OpenXR-Layer-Template](https://github.com/mbucchia/OpenXR-Layer-Template)
- Good starting point for minimal layer
- Includes graphics wrapper for D3D11/D3D12/Vulkan

### OpenXR Specification
- Composition layers: [OpenXR compositing spec](https://registry.khronos.org/OpenXR/specs/1.1/html/xrspec.html#compositing)
- XrCompositionLayerQuad: [OpenXR manual page](https://registry.khronos.org/OpenXR/specs/1.1/man/html/XrCompositionLayerQuad.html)
- API layers: [Loader API layer conventions](https://registry.khronos.org/OpenXR/specs/1.1/loader.html#api-layer-conventions)

## Risks & Mitigations

| Risk | Mitigation |
|------|------------|
| C++ layer crashes DCS | Minimal dependencies, fail-open, app-name gating |
| DCS uses non-OpenXR VR | Accept limitation (SteamVR users may need OpenVR fallback) |
| Per-frame overhead | Non-blocking SHM read, fast D2D render |
| Wrong app affected | App-name gating, layer disable flag |
| Graphics API mismatch | Start D3D11 only, expand if needed |

## Why Not Pure Rust?

Rust CAN implement an OpenXR API layer, but:
1. No templates or examples exist
2. ABI compatibility requires careful FFI
3. Graphics API FFI (D3D11) adds complexity
4. Smaller ecosystem for this use case
5. C++ layer is simpler for this specific task

The recommended hybrid approach: C++ for the layer, Rust for the app, IPC to connect.

## Future Considerations

- **Shared texture pipeline**: Render React UI in Tauri, export D3D11 texture handle, layer imports and blits
- **OpenVR fallback**: For users on SteamVR without OpenXR mode
- **Interaction**: Hit-testing, controller input for overlay interaction
- **Multiple overlays**: Separate quads for different content types

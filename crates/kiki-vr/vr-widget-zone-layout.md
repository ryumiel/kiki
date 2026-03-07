# VR Widget Zone Layout

> **Status:** Implemented
> **Implementation:** `crates/kiki-vr-compositor/src/zone_layout.rs`, `crates/kiki-vr-compositor/src/theme.rs`
> **Priority:** HIGH
> **Component:** `crates/kiki-vr-compositor/src/layout.rs`, `crates/kiki-vr/src/vr_bridge.rs`, `desktop/`

This supporting subsystem note documents the layout engine, configuration
shape, and launcher-preview behavior for VR widgets. The canonical system
topology remains in [../../docs/arch/overview.md](../../docs/arch/overview.md), while protocol
details remain in [../../docs/ipc/vr-overlay-shmem.md](../../docs/ipc/vr-overlay-shmem.md).

## Problem

VR pilots currently have no control over where overlay widgets (subtitles, comms, checklists) appear in their field of view. All widgets are hardcoded to a single vertical stack, which can obscure critical cockpit instruments or feel unnatural depending on the user's headset and seat position.

Requirements:
1. **Configurable Placement**: Users must be able to assign widget types to specific "zones" in VR.
2. **3x3 Anchor Grid**: Simple, intuitive layout using 9 standard anchor points.
3. **Multi-widget Stacking**: Multiple widgets in the same zone must stack logically (Top-down or Bottom-up).
4. **Theme Support**: Consistent styling (colors, fonts, sizes) with user-selectable presets.
5. **Persistence**: Settings must be saved to `settings.json` and manageable via the Launcher UI.

## Design

The system uses a **Zone-to-Cylinder Mapping** strategy. The VR overlay is conceptually a virtual cylinder surrounding the pilot. We divide the front-facing "safe zone" of this cylinder into a 3x3 grid of anchor zones.

### Zone-to-Cylinder Mapping

The cylinder coordinates are expressed as `yaw_deg` (horizontal) and `height_m` (vertical relative to eye level).

| Anchor Zone | Yaw (deg) | Height (m) | Stacking |
|-------------|-----------|------------|----------|
| **TopLeft** | -25.0 | 0.3 | Downward |
| **TopCenter** | 0.0 | 0.3 | Downward |
| **TopRight** | 25.0 | 0.3 | Downward |
| **MiddleLeft** | -35.0 | 0.0 | Downward |
| **Center** | 0.0 | 0.0 | Downward |
| **MiddleRight** | 35.0 | 0.0 | Downward |
| **BottomLeft** | -25.0 | -0.3 | Upward |
| **BottomCenter** | 0.0 | -0.3 | Upward |
| **BottomRight** | 25.0 | -0.3 | Upward |

*Note: Yaw values are approximate and will be scaled by the user's `safe_zone_deg` setting.*

### Theme System

Three built-in theme presets are provided:

1. **Dark (Default)**: Semi-transparent black background, white text. High readability.
2. **Cockpit**: Amber/Green "glass cockpit" style. Minimalist background.
3. **HighContrast**: Solid black background, yellow/cyan text. Maximum legibility.

Users can override specific colors and font sizes in `settings.json`.

## Architecture

```
┌─────────────────────────────────────────────────────────────────┐
│                    Kiki Desktop (Rust Core)                      │
├─────────────────────────────────────────────────────────────────┤
│                                                                  │
│  settings.json ◀──▶  ConfigRegistry  ◀──▶  Launcher UI (React)   │
│                             │                                    │
│                             ▼                                    │
│                      VrBridge (Layout Engine)                    │
│                             │                                    │
│           ┌─────────────────┴─────────────────┐                  │
│           │                                   │                  │
│           ▼                                   ▼                  │
│   Theme Selection                  Zone Layout Logic             │
│   (Apply Styles)                   (Group by Anchor)             │
│           │                                   │                  │
│           └─────────────────┬─────────────────┘                  │
│                             │                                    │
│                             ▼                                    │
│                      kiki-vr-compositor (Atlas)                       │
│                             │                                    │
│                             ▼                                    │
│                      Shared Memory (SHM)                         │
│                                                                  │
└─────────────────────────────────────────────────────────────────┘
```

## Data Model

The configuration is stored in the `vr` section of `settings.json`.

### AnchorZone (Enum)
- `TopLeft`, `TopCenter`, `TopRight`
- `MiddleLeft`, `Center`, `MiddleRight`
- `BottomLeft`, `BottomCenter`, `BottomRight`

### ZoneConfig (Struct)

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `anchor` | `AnchorZone` | (Varies) | The 3x3 grid position |
| `max_stack` | `u32` | 3 | Max widgets allowed in this zone |
| `dismiss_ms` | `u32` | 5000 | Auto-hide timer for widgets in this zone |
| `width_m` | `f32` | 0.5 | Physical width on the virtual cylinder |
| `depth_m` | `f32` | 0.2 | Physical height per widget in this zone |

### StyleConfig (Struct)
- `font_size_px`: Default 32
- `padding_px`: Default 10
- `bg_color`: Hex string (e.g., "#000000CC")
- `text_color`: Hex string (e.g., "#FFFFFF")

### VrSettings (Struct)
- `safe_zone_deg`: `f32` (Default 90.0) - Total horizontal span of the 3x3 grid
- `cylinder_radius`: `f32` (Default 1.5) - Distance from eyes to overlay
- `cylinder_vertical_offset`: `f32` (Default 0.0) - Global height adjustment
- `theme_preset`: `ThemePreset` (Dark, Cockpit, HighContrast)
- `subtitle_zone`: `ZoneConfig`
- `comms_zone`: `ZoneConfig`
- `checklist_zone`: `ZoneConfig`
- `style_overrides`: `Option<StyleConfig>`

For full field definitions and types, see [../../contracts/vr-overlay-shmem.schema.json](../../contracts/vr-overlay-shmem.schema.json).

## Data Flow

1. **Configuration Load**: `VrBridge` reads `VrSettings` from the global `ConfigRegistry`.
2. **Event Arrival**: An `OverlayPayload` (e.g., Subtitle) arrives from the Agent or Core.
3. **Zone Resolution**: `VrBridge` looks up the `ZoneConfig` for that widget kind (e.g., `subtitle_zone`).
4. **Layout Calculation**:
    - Group active widgets by their assigned `AnchorZone`.
    - For each zone, calculate the `height_m` for each widget based on its stack position and stacking direction.
    - Map `AnchorZone` to `yaw_rad` based on `safe_zone_deg`.
5. **Atlas Rendering**: `kiki-vr-compositor` renders each widget text into the bitmap atlas using `StyleConfig`.
6. **SHM Publication**: Updated `LayoutDescriptor` and `AtlasSlot` are written to triple-buffered shared memory.

## Key Decisions

| Decision | Selection | Rationale |
|----------|-----------|-----------|
| **Atlas Management** | Full re-render | `ShelfPacker` is append-only and lacks reclamation. Given low widget count (max 32), clearing the atlas and re-rendering all active widgets is safer and avoids fragmentation. |
| **Stacking Logic** | Anchor-dependent | Top zones stack downward from anchor; Bottom zones stack upward from anchor. Ensures widgets don't "float" into the center. |
| **Font Support** | Hardcoded "Segoe UI" | Standard on Windows, high legibility, avoids font discovery/loading complexity in MVP. |
| **Animation** | None | Opacity/fade animations would require high-frequency SHM updates, increasing CPU/power usage in VR. |

## Constraints

- **Protocol Stability**: No changes allowed to `protocol.rs` or `protocol.h`. Must work with existing OpenXR layer binary.
- **Dependency Isolation**: `kiki-vr-compositor` MUST NOT depend on `kiki-core`.
- **Performance**: Atlas re-render + SHM write must complete within <16ms (60fps) to avoid stuttering in the overlay, though the VR scene itself is decoupled.
- **No Interaction**: Overlays remain non-interactive (no mouse/gaze clicking).

## Configuration Example (`settings.json`)

```json
{
  "vr": {
    "safe_zone_deg": 80.0,
    "cylinder_radius": 1.2,
    "theme_preset": "Cockpit",
    "subtitle_zone": {
      "anchor": "BottomCenter",
      "max_stack": 2,
      "dismiss_ms": 3000,
      "width_m": 0.8,
      "depth_m": 0.15
    },
    "comms_zone": {
      "anchor": "TopRight",
      "max_stack": 5,
      "dismiss_ms": 10000,
      "width_m": 0.4,
      "depth_m": 0.25
    },
    "checklist_zone": {
      "anchor": "MiddleLeft",
      "max_stack": 1,
      "dismiss_ms": 0,
      "width_m": 0.5,
      "depth_m": 0.6
    }
  }
}
```

## UI Mockup: Launcher VR Overlay Tab

The "VR Overlay" settings tab will feature:

1. **Global Settings**:
    - **Safe Zone Span**: Slider (40° to 120°)
    - **Cylinder Radius**: Slider (0.5m to 3.0m)
    - **Vertical Offset**: Slider (-1.0m to 1.0m)
    - **Theme**: Dropdown (Dark, Cockpit, High Contrast)

2. **Visual Layout Grid**:
    - A 3x3 grid visualization showing which widget types are assigned to which anchors.
    - Click a cell to see/edit the widgets assigned there.

3. **Per-Widget Controls** (Subtitle, Comms, Checklist):
    - **Enabled**: Toggle
    - **Zone**: Dropdown (TopLeft to BottomRight)
    - **Max Visible**: Spinner (1 to 10)
    - **Auto-Dismiss**: Number input (ms, 0 for infinite)
    - **Width / Height**: Sliders (meters)

4. **Actions**:
    - **Launch Preview**: Opens the `kiki-vr-compositor` preview window (SHM consumer mode, requires live VrBridge).
    - **Preview Config**: Previews saved settings with realistic mock content via `preview --standalone --config <path>` (or `--headless --output <path> --config <path>` for export).
    - **Save Changes**: Persists to `settings.json`.

## Verification Plan

- [ ] `cargo test -p kiki-vr-compositor` passes with new layout logic.
- [ ] `node scripts/validate-doc-paths.mjs` reports zero broken links.
- [ ] Manual verification via `preview` binary showing 3x3 anchor placement.

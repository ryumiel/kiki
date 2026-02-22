# UI Reorganization Design Document

## Overview
The Jarvis Launcher UI has been reorganized to improve usability, scalability, and maintainability. The previous single-page layout with multiple panels has been replaced with a sidebar-based navigation system, dividing the application into distinct, focused views.

## Goals
1. **Improve Usability**: Group related features into logical sections to reduce cognitive load.
2. **Enhance Scalability**: Provide a structure that can easily accommodate new features and settings without cluttering the interface.
3. **Increase Maintainability**: Extract monolithic components into smaller, focused view components.
4. **Modernize Aesthetics**: Implement a clean, sidebar-driven layout with consistent styling.

## Architecture Changes

### 1. Sidebar Navigation
A new sidebar component (`Sidebar.tsx`) has been introduced to handle navigation between different views. The sidebar includes:
- **Dashboard**: High-level system status and quick actions.
- **Comms & Transcripts**: Real-time message logs and communication history.
- **Telemetry**: Core state inspection and raw data viewing.
- **Intent Testing**: Tools for testing speech recognition and intent matching.
- **Settings**: Configuration options, including General, VR Overlay, Audio, and PTT settings.

### 2. View Components
The monolithic `App.tsx` has been refactored, extracting its contents into dedicated view components located in `src/components/views/`:
- `DashboardView.tsx`: Displays service status, DCS integration status, and quick actions.
- `TranscriptView.tsx`: Renders the Jarvis Message Log.
- `TelemetryView.tsx`: Provides access to the Core State Inspector and raw state data.
- `SettingsView.tsx`: A tabbed interface for managing various configuration categories (General, VR Overlay, Audio Devices, PTT Bindings).

### 3. CSS Grid Layout
The main application layout now utilizes CSS Grid to manage the sidebar and main content area efficiently. This ensures a responsive and consistent layout across different window sizes.

## Component Structure

```
launcher/src/
├── App.tsx                 # Main application shell, manages state and routing
├── components/
│   ├── Sidebar.tsx         # Navigation sidebar
│   ├── views/
│   │   ├── DashboardView.tsx   # System status and quick actions
│   │   ├── TranscriptView.tsx  # Message logs
│   │   ├── TelemetryView.tsx   # Core state inspection
│   │   └── SettingsView.tsx    # Configuration tabs
│   ├── settings/           # Settings-specific components
│   ├── audio/              # Audio-specific components
│   └── intents/            # Intent testing components
└── App.css                 # Global styles and layout definitions
```

## Testing Strategy
The Playwright E2E test suite has been updated to reflect the new UI structure.
- **Navigation Tests**: Verify that clicking sidebar items correctly switches the active view.
- **Component Tests**: Ensure that elements previously on the main page are now correctly located within their respective views.
- **State Viewer Tests**: Updated to handle the new DOM structure and ensure the modal functions correctly.
- **Settings Tests**: Verified that configuration editing, including dropdowns and boolean toggles, works as expected within the new tabbed interface.

## Future Considerations
- **Dynamic Routing**: If the application grows further, consider implementing a dedicated routing library (e.g., React Router) for better URL management and deep linking.
- **Theming**: Expand the CSS variables system to support multiple themes (e.g., light mode, high contrast).
- **Accessibility**: Ensure all new interactive elements are fully accessible via keyboard and screen readers.

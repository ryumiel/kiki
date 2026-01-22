# Design: Desktop Overlay

> **Status:** Approved
> **Priority:** MEDIUM
> **Component:** desktop-client/ (new)

## Problem

The core emits overlay payloads (subtitle, comm card, checklist) but nothing renders them.
For MVP, we need a simple desktop overlay that:
- Shows subtitles (voice transcription)
- Shows comm cards (graded communication results)
- Shows checklist widget (current step)
- Works alongside DCS window

## Options Considered

| Option | Pros | Cons |
|--------|------|------|
| Electron overlay | Cross-platform, web tech | Heavy, complex transparency |
| Tauri overlay | Lightweight Rust, web UI | Less mature overlay support |
| Native Win32 | True overlay, low latency | Windows only, complex |
| Browser window | Simple, fast iteration | Not a true overlay |

**Decision:** Start with **Electron** for rapid iteration, migrate to native later if needed.

## Architecture

```
┌─────────────────────────────────────────────────────────────────┐
│                     Desktop Overlay                              │
├─────────────────────────────────────────────────────────────────┤
│                                                                  │
│  ┌─────────────────────────────────────────────────────────────┐│
│  │                    Electron Main Process                    ││
│  │  - WebSocket client to Core (ws://127.0.0.1:7200)          ││
│  │  - Window management (always-on-top, click-through)        ││
│  │  - System tray icon                                         ││
│  └─────────────────────────────────────────────────────────────┘│
│                              │                                   │
│                              ▼                                   │
│  ┌─────────────────────────────────────────────────────────────┐│
│  │                    Electron Renderer                        ││
│  │  - React/Preact UI                                          ││
│  │  - Overlay components (Subtitle, CommCard, Checklist)       ││
│  │  - Animations and transitions                               ││
│  └─────────────────────────────────────────────────────────────┘│
│                                                                  │
└─────────────────────────────────────────────────────────────────┘
```

## Overlay Payloads (from Core)

### Subtitle

```typescript
{
  type: "subtitle",
  text: "Texaco, Sniper 3-1, request refuel",
  confidence: 0.95,
  timestamp: 1706000000000
}
```

**Rendering:**
- Bottom-center of screen
- Fade in/out with 3s display time
- Lower confidence = yellow tint

### Comm Card

```typescript
{
  type: "comm_card",
  intent: "COMMS.TANKER_REQUEST_REFUEL",
  user_line: "Texaco, Sniper 3, refuel",
  gold_line: "Texaco, Sniper 3-1, approaching for refuel",
  grade: "B",
  blocked: null,
  timestamp: 1706000000000
}
```

**Rendering:**
- Upper-right corner
- Shows user line vs gold line (diff highlighted)
- Grade badge (A/B/C/F)
- 5s display, slide out

### Checklist Widget

```typescript
{
  type: "checklist",
  checklist_id: "landing",
  current_step: 2,
  steps: [
    { text: "Gear - DOWN", status: "complete" },
    { text: "Flaps - FULL", status: "current" },
    { text: "Hook - DOWN", status: "pending" },
    { text: "DLC - ON", status: "pending" }
  ],
  timestamp: 1706000000000
}
```

**Rendering:**
- Left side of screen
- Compact list with checkmarks
- Current step highlighted
- Auto-hides when complete

### Warning Banner

```typescript
{
  type: "warning",
  text: "ON SPEED",
  priority: "high",
  timestamp: 1706000000000
}
```

**Rendering:**
- Top-center
- High priority = red, pulsing
- Auto-dismiss after 2s

## Window Configuration

```typescript
const overlayWindow = new BrowserWindow({
  width: 400,
  height: 800,
  x: screenWidth - 420,
  y: 100,
  transparent: true,
  frame: false,
  alwaysOnTop: true,
  skipTaskbar: true,
  focusable: false,
  webPreferences: {
    nodeIntegration: false,
    contextIsolation: true,
    preload: path.join(__dirname, 'preload.js')
  }
});

// Make window click-through (Windows)
overlayWindow.setIgnoreMouseEvents(true, { forward: true });
```

## Project Structure

```
desktop-client/
├── package.json
├── electron/
│   ├── main.ts           # Main process
│   ├── preload.ts        # Preload script
│   └── ws-client.ts      # WebSocket to core
├── src/
│   ├── App.tsx           # Root component
│   ├── components/
│   │   ├── Subtitle.tsx
│   │   ├── CommCard.tsx
│   │   ├── Checklist.tsx
│   │   └── Warning.tsx
│   └── styles/
│       └── overlay.css
└── index.html
```

## Implementation Steps

1. Create Electron project with Vite
2. Implement WebSocket client to core
3. Create overlay components
4. Add window transparency and click-through
5. Add system tray with toggle
6. Test alongside DCS

## Dependencies

```json
{
  "devDependencies": {
    "electron": "^28.0.0",
    "electron-builder": "^24.0.0",
    "vite": "^5.0.0",
    "@vitejs/plugin-react": "^4.0.0"
  },
  "dependencies": {
    "react": "^18.0.0",
    "react-dom": "^18.0.0",
    "ws": "^8.16.0"
  }
}
```

## Success Criteria

- [ ] Overlay window stays on top of DCS
- [ ] Subtitles display and fade
- [ ] Comm cards show with diff highlighting
- [ ] Checklist widget updates in real-time
- [ ] Click-through works (can click DCS through overlay)
- [ ] System tray toggle to show/hide

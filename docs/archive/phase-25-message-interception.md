> **ARCHIVED**: This document describes the original TCP-based Lua integration approach (port 44100).
> This was superseded by VAICOM PRO UDP integration in January 2026.
> See `src/adapters/vaicom/` for current implementation.
> Preserved for historical context and design rationale.

---

# Phase 25: Message Interception

> **Status Update (January 2026)**: Message hooks implemented via VAICOM port 44111. See `src/adapters/vaicom/events.rs`. The design below is preserved for historical context.

> **Status:** Implemented  
> **Priority:** Medium  
> **Dependencies:** Phase 21 (DCS Lua Integration), Phase 22 (Comm Automation)

## Goal

Capture and display AI/game-generated messages, enabling:

- Display ATC, AWACS, tanker responses as subtitles
- Correlate responses to player requests
- Log full conversation transcripts
- Optional voice readback of AI messages

## Background

When the player makes a radio call in DCS, AI units respond with text and voice. Currently, these responses only appear in DCS's message log and are spoken in-game.

**Target state:** Jarvis captures these messages and displays them in the overlay, creating a unified conversation view.

## Design

### Message Hook Architecture

DCS provides message callbacks in the scripting environment:

```lua
-- Message lifecycle hooks
world.addEventHandler({
    onEvent = function(self, event)
        if event.id == world.event.S_EVENT_MESSAGE then
            -- Handle message event
        end
    end
})

-- Alternative: Direct message hooks (VAICOM pattern)
local originalSendMessage = net.send_chat
net.send_chat = function(msg, all)
    jarvis.onChatMessage(msg, all)
    originalSendMessage(msg, all)
end
```

### Message Types to Capture

| Source | Example | Priority |
|--------|---------|----------|
| ATC | "Sniper 3-1, cleared to land runway 27" | High |
| AWACS | "Sniper, Magic, picture: 2 groups..." | High |
| Tanker | "Sniper 3-1, cleared to precontact" | High |
| Carrier | "Sniper 3-1, roger ball" | High |
| Wingman | "Copy, engaging" | Medium |
| JTAC | "Sniper 3-1, target coordinates..." | Medium |

### Protocol Extension

```typescript
// DCS → Core event
interface MessageEvent {
    type: "message";
    payload: {
        text: string;
        sender?: string;
        recipient?: string;
        timestamp: number;
        message_type: "radio" | "text" | "notification";
        frequency_hz?: number;
    };
}

// Correlated conversation entry
interface ConversationEntry {
    id: string;
    direction: "outbound" | "inbound";
    text: string;
    sender: string;
    timestamp: number;
    correlation_id?: string;  // Links response to request
}
```

### Message Correlation

Link AI responses to player requests:

```typescript
// Request tracking
interface PendingRequest {
    id: string;
    intent: string;
    recipient: string;
    timestamp: number;
    expected_response_patterns: RegExp[];
}

// Correlation logic
function correlateMessage(message: MessageEvent, pending: PendingRequest[]): string | null {
    // Match by recipient/sender
    for (const request of pending) {
        if (message.payload.sender === request.recipient) {
            // Check if response matches expected patterns
            for (const pattern of request.expected_response_patterns) {
                if (pattern.test(message.payload.text)) {
                    return request.id;
                }
            }
        }
    }
    return null;
}
```

## Implementation

### Lua Script Updates

```lua
-- Add to JarvisExport.lua

local messageQueue = {}

-- Message event handler
local messageHandler = {
    onEvent = function(self, event)
        if event.id == world.event.S_EVENT_MESSAGE then
            local msg = {
                type = "message",
                payload = {
                    text = event.text,
                    sender = event.sender and event.sender:getName() or nil,
                    timestamp = timer.getTime(),
                    message_type = "radio"
                }
            }
            table.insert(messageQueue, msg)
        end
    end
}
world.addEventHandler(messageHandler)

-- Alternative: Hook into RadioCommandDialogsPanel messages
-- This provides more detailed message info
local function hookRadioMessages()
    -- Intercept message display
    local originalShowMessage = UI.showMessage
    if originalShowMessage then
        UI.showMessage = function(text, duration, color)
            jarvis.send({
                type = "message",
                payload = {
                    text = text,
                    timestamp = timer.getTime(),
                    message_type = "notification"
                }
            })
            return originalShowMessage(text, duration, color)
        end
    end
end

-- Send queued messages each frame
function jarvis.flushMessages()
    for _, msg in ipairs(messageQueue) do
        jarvis.send(msg)
    end
    messageQueue = {}
end

-- Add to onFrame
local oldOnFrame = jarvis.onFrame
jarvis.onFrame = function()
    oldOnFrame()
    jarvis.flushMessages()
end
```

### Core Message Handler

```rust
// core/src/messages/mod.rs

pub struct MessageManager {
    pending_requests: Vec<PendingRequest>,
    conversation: Vec<ConversationEntry>,
    overlay_tx: mpsc::Sender<OverlayPayload>,
}

impl MessageManager {
    pub fn on_outbound_comm(&mut self, intent: &CommIntent, request_id: &str) {
        // Track outbound request for correlation
        self.pending_requests.push(PendingRequest {
            id: request_id.to_string(),
            intent: intent.id.clone(),
            recipient: intent.recipient.clone().unwrap_or_default(),
            timestamp: Instant::now(),
            expected_patterns: intent.expected_response_patterns.clone(),
        });
        
        // Add to conversation
        self.conversation.push(ConversationEntry {
            id: Uuid::new_v4().to_string(),
            direction: Direction::Outbound,
            text: intent.rendered_line.clone(),
            sender: "Player".to_string(),
            timestamp: chrono::Utc::now().timestamp(),
            correlation_id: Some(request_id.to_string()),
        });
    }
    
    pub async fn on_dcs_message(&mut self, event: MessageEvent) {
        // Try to correlate with pending request
        let correlation = self.correlate(&event);
        
        // Add to conversation
        let entry = ConversationEntry {
            id: Uuid::new_v4().to_string(),
            direction: Direction::Inbound,
            text: event.payload.text.clone(),
            sender: event.payload.sender.clone().unwrap_or("Unknown".to_string()),
            timestamp: event.payload.timestamp as i64,
            correlation_id: correlation,
        };
        self.conversation.push(entry.clone());
        
        // Send to overlay
        self.overlay_tx.send(OverlayPayload::Subtitle {
            text: format!("{}: {}", entry.sender, entry.text),
            duration_ms: 5000,
            source: SubtitleSource::GameMessage,
        }).await.ok();
        
        // Clean up old pending requests
        self.cleanup_pending();
    }
    
    fn correlate(&self, event: &MessageEvent) -> Option<String> {
        for request in &self.pending_requests {
            if let Some(sender) = &event.payload.sender {
                if sender.eq_ignore_ascii_case(&request.recipient) {
                    // Match found
                    return Some(request.id.clone());
                }
            }
        }
        None
    }
}
```

### Overlay Integration

Display messages in the overlay:

```typescript
// Overlay payload for AI messages
interface MessageOverlayPayload {
    type: "ai_message";
    sender: string;
    text: string;
    is_response: boolean;
    related_request?: string;  // What the player said
}

// Desktop overlay component
function AIMessageCard({ message }: { message: MessageOverlayPayload }) {
    return (
        <div className="ai-message-card">
            <div className="sender">{message.sender}</div>
            <div className="text">{message.text}</div>
            {message.related_request && (
                <div className="context">
                    Response to: "{message.related_request}"
                </div>
            )}
        </div>
    );
}
```

### Conversation Logging

```rust
// core/src/logging/conversation.rs

pub struct ConversationLogger {
    log_path: PathBuf,
    current_session: Vec<ConversationEntry>,
}

impl ConversationLogger {
    pub fn log_entry(&mut self, entry: &ConversationEntry) {
        self.current_session.push(entry.clone());
        
        // Append to log file
        let line = format!(
            "[{}] {} ({}): {}\n",
            entry.timestamp,
            entry.sender,
            if entry.direction == Direction::Outbound { "OUT" } else { "IN" },
            entry.text
        );
        
        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log_path) 
        {
            file.write_all(line.as_bytes()).ok();
        }
    }
    
    pub fn get_recent(&self, count: usize) -> Vec<&ConversationEntry> {
        self.current_session.iter().rev().take(count).collect()
    }
}
```

### Voice Readback (Optional)

Read AI messages aloud using TTS:

```typescript
// agent-service/src/voice/readback.ts

export class MessageReadback {
    private ttsClient: TTSClient;
    private enabled: boolean = true;
    
    async readMessage(message: MessageEvent) {
        if (!this.enabled) return;
        
        // Format for speech
        const speech = this.formatForSpeech(message);
        
        // Speak via xAI/LiveKit
        await this.ttsClient.speak(speech);
    }
    
    private formatForSpeech(message: MessageEvent): string {
        const sender = message.payload.sender || "Unknown";
        const text = message.payload.text;
        
        // Clean up text for speech
        return `${sender} says: ${text}`;
    }
}
```

## File Changes

| File | Action |
|------|--------|
| `scripts/dcs/JarvisExport.lua` | Update (add message hooks) |
| `core/src/messages/mod.rs` | Create |
| `core/src/messages/correlation.rs` | Create |
| `core/src/logging/conversation.rs` | Create |
| `desktop-overlay/src/components/AIMessage.tsx` | Create |
| `agent-service/src/voice/readback.ts` | Create (optional) |

## Expected Response Patterns

Define patterns for correlating responses:

```typescript
const responsePatterns: Record<string, RegExp[]> = {
    "COMMS.TANKER_REQUEST_REFUEL": [
        /cleared to rejoin/i,
        /negative, track/i,
        /stand by/i,
    ],
    "COMMS.TANKER_READY_PRECONTACT": [
        /cleared to precontact/i,
        /hold your position/i,
    ],
    "COMMS.BALL_CALL": [
        /roger ball/i,
        /clara/i,
        /wave off/i,
        /bolter/i,
    ],
    "COMMS.ATC_REQUEST_LANDING": [
        /cleared to land/i,
        /hold short/i,
        /negative/i,
    ],
};
```

## Testing

### Unit Tests

- Message parsing from DCS events
- Correlation logic
- Conversation logging format

### Integration Tests

1. Send comm request → Receive AI response → Verify correlation
2. Multiple overlapping requests → Verify correct correlation
3. Timeout on no response → Verify cleanup

### Manual Testing

1. Request tanker refuel
2. Verify tanker response appears in overlay
3. Check conversation log
4. Test with voice readback enabled

## Success Criteria

- [ ] AI messages captured from DCS
- [ ] Messages displayed in overlay with sender
- [ ] Responses correlated to player requests
- [ ] Conversation log persisted to disk
- [ ] Voice readback works (optional feature)

## UX Considerations

### Subtitle Positioning

```
┌─────────────────────────────────────┐
│                                     │
│                                     │
│                                     │
│                                     │
├─────────────────────────────────────┤
│ [AWACS] Sniper, Magic, picture:     │
│ 2 groups, bullseye 270/45           │
└─────────────────────────────────────┘
```

### Message Stacking

When multiple messages arrive:

```
[Tanker] Sniper 3-1, cleared precontact
[AWACS] Sniper, Magic, bandit 030/20
[ATC] All aircraft, weather update...
```

### Fade Timing

- Short messages: 3 seconds
- Medium messages: 5 seconds
- Long messages: 8 seconds
- Critical (wave off, etc.): Hold until dismissed

## Risks

| Risk | Mitigation |
|------|------------|
| Message hook unavailable | Fallback to event-based capture |
| Performance impact | Batch messages, limit queue size |
| Message spam | Rate limit display, prioritize |
| Encoding issues | Handle UTF-8, strip special chars |

## Future Enhancements

- **Smart filtering:** Only show relevant messages
- **Translation:** Translate non-English comms
- **Sentiment analysis:** Detect urgency in messages
- **Voice synthesis:** Custom RIO voice for readback
- **Message search:** Query conversation history

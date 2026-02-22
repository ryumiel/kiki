import React, { useState } from 'react';
import { LogMessage } from '../../lib/transcript-dedup';
import { PttChannel } from '../../App';

interface TranscriptViewProps {
  messages: LogMessage[];
  agentConnected: boolean;
  agentStatus: "idle" | "listening" | "processing" | "responding";
  devPttOverrides: Record<PttChannel, boolean>;
  toggleDevPtt: (channel: PttChannel) => Promise<void>;
}

export const TranscriptView: React.FC<TranscriptViewProps> = ({
  messages,
  agentConnected,
  agentStatus,
  devPttOverrides,
  toggleDevPtt
}) => {
  const [showDevControls, setShowDevControls] = useState(false);
  const pttChannels: PttChannel[] = ["Radio1", "Radio2", "Ics", "JarvisDirect", "ReservedMp"];

  return (
    <div className="tab-content overlay-tab" style={{ display: 'flex', flexDirection: 'column', height: '100%' }}>
      <div style={{ display: 'flex', justifyContent: 'flex-end', marginBottom: '10px' }}>
        <button 
          onClick={() => setShowDevControls(!showDevControls)}
          style={{
            background: 'transparent',
            border: '1px solid var(--accent)',
            color: 'var(--text-secondary)',
            padding: '4px 12px',
            borderRadius: '4px',
            cursor: 'pointer',
            fontSize: '0.8rem'
          }}
        >
          {showDevControls ? 'Hide Dev PTT Controls' : 'Show Dev PTT Controls'}
        </button>
      </div>

      {showDevControls && (
        <div className="panel controls-panel" style={{ marginBottom: '15px', flexShrink: 0 }}>
          <h2 style={{ marginTop: 0, marginBottom: '10px', fontSize: '1rem' }}>Dev PTT Controls</h2>
          <div className="dev-controls-grid" style={{ display: 'flex', gap: '10px', flexWrap: 'wrap' }}>
            {pttChannels.map(channel => (
              <button
                key={channel}
                className={`control-btn ${devPttOverrides[channel] ? 'start' : ''}`}
                onClick={() => toggleDevPtt(channel)}
                style={{ 
                  backgroundColor: devPttOverrides[channel] ? '#4caf50' : '#333',
                  padding: '8px 16px',
                  border: 'none',
                  borderRadius: '4px',
                  color: 'white',
                  cursor: 'pointer',
                  flex: 1,
                  minWidth: '120px'
                }}
              >
                {devPttOverrides[channel] ? 'Release ' : 'Press '} {channel}
              </button>
            ))}
          </div>
        </div>
      )}

      <div className="panel log-panel" style={{ flex: 1, display: 'flex', flexDirection: 'column', minHeight: 0 }}>
        <div className={`status-bar ${agentConnected ? agentStatus : "disconnected"}`} style={{ flexShrink: 0 }}>
          <div className="status-indicator"></div>
          <div className="status-text">
            {!agentConnected && "Agent Disconnected"}
            {agentConnected && agentStatus === "idle" && "Ready"}
            {agentConnected && agentStatus === "listening" && "Listening..."}
            {agentConnected && agentStatus === "processing" && "Thinking..."}
            {agentConnected && agentStatus === "responding" && "Speaking..."}
          </div>
        </div>
        <h2 style={{ flexShrink: 0 }}>Jarvis Message Log</h2>
        <div className="message-log" style={{ flex: 1, overflowY: 'auto', minHeight: 0 }}>
          {messages.length === 0 ? (
            <div className="empty-log">No messages yet...</div>
          ) : (
            messages.map((msg, i) => (
              <div key={msg.id + i} className={`log-entry ${msg.speaker.toLowerCase()} ${msg.isStatus ? 'status-entry' : ''}`}>
                <span className="timestamp">
                  [{new Date(msg.timestamp).toLocaleTimeString([], {hour12: false, hour: '2-digit', minute:'2-digit', second:'2-digit'})}]
                </span>
                <span className={`speaker-badge ${msg.speaker.toLowerCase()}`}>{msg.speaker}</span>
                <span className="message-text">{msg.text}</span>
              </div>
            ))
          )}
        </div>
      </div>
    </div>
  );
};

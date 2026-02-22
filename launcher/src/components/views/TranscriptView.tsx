import React from 'react';
import { LogMessage } from '../../lib/transcript-dedup';

interface TranscriptViewProps {
  messages: LogMessage[];
  agentConnected: boolean;
  agentStatus: "idle" | "listening" | "processing" | "responding";
}

export const TranscriptView: React.FC<TranscriptViewProps> = ({
  messages,
  agentConnected,
  agentStatus
}) => {
  return (
    <div className="tab-content overlay-tab">
      <div className="dashboard-grid">
        <div className="panel log-panel">
          <div className={`status-bar ${agentConnected ? agentStatus : "disconnected"}`}>
            <div className="status-indicator"></div>
            <div className="status-text">
              {!agentConnected && "Agent Disconnected"}
              {agentConnected && agentStatus === "idle" && "Ready"}
              {agentConnected && agentStatus === "listening" && "Listening..."}
              {agentConnected && agentStatus === "processing" && "Thinking..."}
              {agentConnected && agentStatus === "responding" && "Speaking..."}
            </div>
          </div>
          <h2>Jarvis Message Log</h2>
          <div className="message-log">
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
    </div>
  );
};

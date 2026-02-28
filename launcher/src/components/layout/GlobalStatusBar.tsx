import React from 'react';
import type { PttState } from '../../core/pttApi';

interface GlobalStatusBarProps {
  pttState: PttState | null;
  agentStatus: "idle" | "listening" | "processing" | "responding";
}

export const GlobalStatusBar: React.FC<GlobalStatusBarProps> = ({ pttState, agentStatus }) => {
  const isTx = !!pttState?.active_channel;
  const isListening = pttState?.is_listening;
  
  let pttClass = "idle";
  let pttText = "Idle";
  
  if (isTx) {
    pttClass = "tx";
    pttText = `TX: ${pttState.active_channel}`;
  } else if (isListening) {
    pttClass = "listening";
    pttText = `Listening: ${pttState.listening_channel}`;
  }

  return (
    <footer className="global-status-bar">
      <div className="status-bar-left">
        <div className={`ptt-indicator ${pttClass}`}>
          <span className="indicator-dot"></span>
          {pttText}
        </div>
      </div>
      <div className="status-bar-right">
        <div className={`agent-state ${agentStatus}`}>
          Agent: {agentStatus.toUpperCase()}
        </div>
      </div>
    </footer>
  );
};

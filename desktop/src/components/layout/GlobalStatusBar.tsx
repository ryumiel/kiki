import type React from "react";
import { useFlightStore } from "../../stores/flightStore";
import { useSessionStore } from "../../stores/sessionStore";

export const GlobalStatusBar: React.FC = () => {
  const pttState = useFlightStore((s) => s.pttState);
  const rioStatus = useSessionStore((s) => s.rioStatus);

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
        <div className={`rio-state ${rioStatus}`}>
          Rio: {rioStatus.toUpperCase()}
        </div>
      </div>
    </footer>
  );
};

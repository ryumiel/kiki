import type React from "react";
import { useEffect, useState } from "react";
import type { PttSlotInfo, PttTxSlot } from "../../core/pttApi";
import * as pttApi from "../../core/pttApi";
import { useConnectivityStore } from "../../stores/connectivityStore";
import { useSessionStore } from "../../stores/sessionStore";
import { useUiStore } from "../../stores/uiStore";

export const TranscriptView: React.FC = () => {
  const messages = useSessionStore((s) => s.messages);
  const rioStatus = useSessionStore((s) => s.rioStatus);
  const rioConnected =
    useConnectivityStore((s) => s.connectivity?.rio.connected) ?? false;
  const devPttOverrides = useUiStore((s) => s.devPttOverrides);
  const toggleDevPtt = useUiStore((s) => s.toggleDevPtt);
  const setActiveTab = useUiStore((s) => s.setActiveTab);
  const [showDevControls, setShowDevControls] = useState(false);
  const [slotInfos, setSlotInfos] = useState<PttSlotInfo[]>([]);
  const pttChannels: PttTxSlot[] = ["TX1", "TX2", "TX3", "TX4"];

  // Fetch slot info once when dev controls become visible
  useEffect(() => {
    if (!showDevControls) return;
    let cancelled = false;
    pttApi
      .getPttSlotInfo()
      .then((infos) => {
        if (!cancelled) setSlotInfos(infos);
      })
      .catch((e) => console.error("get_ptt_slot_info failed:", e));
    return () => {
      cancelled = true;
    };
  }, [showDevControls]);

  return (
    <div
      className="tab-content overlay-tab"
      style={{ display: "flex", flexDirection: "column", height: "100%" }}
    >
      <div
        className="panel log-panel"
        style={{
          flex: 1,
          display: "flex",
          flexDirection: "column",
          minHeight: 0,
        }}
      >
        <div
          className={`status-bar ${rioConnected ? rioStatus : "disconnected"}`}
          style={{ flexShrink: 0 }}
        >
          <div className="status-indicator"></div>
          <div className="status-text">
            {!rioConnected && "Rio Disconnected"}
            {rioConnected && rioStatus === "idle" && "Ready"}
            {rioConnected && rioStatus === "listening" && "Listening..."}
            {rioConnected && rioStatus === "processing" && "Thinking..."}
            {rioConnected && rioStatus === "responding" && "Speaking..."}
          </div>
        </div>
        {!rioConnected && (
          <p>
            Open{" "}
            <button type="button" onClick={() => setActiveTab("dashboard")}>
              Dashboard Services
            </button>{" "}
            to check or start Rio.
          </p>
        )}
        <h2 style={{ flexShrink: 0 }}>Kiki Message Log</h2>
        <div
          className="message-log"
          style={{ flex: 1, overflowY: "auto", minHeight: 0 }}
        >
          {messages.length === 0 ? (
            <div className="empty-log">No messages yet...</div>
          ) : (
            messages.map((msg) => (
              <div
                key={`${msg.id}-${msg.timestamp}`}
                className={`log-entry ${msg.speaker.toLowerCase()} ${msg.isStatus ? "status-entry" : ""}`}
              >
                <span className="timestamp">
                  [
                  {new Date(msg.timestamp).toLocaleTimeString([], {
                    hour12: false,
                    hour: "2-digit",
                    minute: "2-digit",
                    second: "2-digit",
                  })}
                  ]
                </span>
                <span className={`speaker-badge ${msg.speaker.toLowerCase()}`}>
                  {msg.speaker}
                </span>
                <span className="message-text">{msg.text}</span>
              </div>
            ))
          )}
        </div>
      </div>
      <div
        style={{
          display: "flex",
          justifyContent: "flex-end",
          marginBottom: "10px",
        }}
      >
        <button
          type="button"
          aria-expanded={showDevControls}
          aria-controls={showDevControls ? "dev-ptt-controls" : undefined}
          onClick={() => setShowDevControls(!showDevControls)}
          style={{
            background: "transparent",
            border: "1px solid var(--accent)",
            color: "var(--text-secondary)",
            padding: "4px 12px",
            borderRadius: "4px",
            cursor: "pointer",
            fontSize: "0.8rem",
          }}
        >
          {showDevControls ? "Hide Dev PTT Controls" : "Show Dev PTT Controls"}
        </button>
      </div>

      {showDevControls && (
        <div
          id="dev-ptt-controls"
          className="panel controls-panel"
          style={{ marginBottom: "15px", flexShrink: 0 }}
        >
          <h2 style={{ marginTop: 0, marginBottom: "10px", fontSize: "1rem" }}>
            Dev PTT Controls
          </h2>
          <div
            className="dev-controls-grid"
            style={{ display: "flex", gap: "10px", flexWrap: "wrap" }}
          >
            {pttChannels.map((channel) => {
              const info = slotInfos.find((s) => s.slot === channel);
              const label = info ? `${channel} (${info.label})` : channel;
              const freqStr = info?.frequency_mhz
                ? `${info.frequency_mhz.toFixed(3)} MHz`
                : "";
              const recipientStr =
                info?.recipients.map((r) => r.callsign).join(", ") || "";
              return (
                <button
                  type="button"
                  key={channel}
                  className={`control-btn ${devPttOverrides[channel] ? "start" : ""}`}
                  onClick={() => toggleDevPtt(channel)}
                  title={
                    recipientStr ? `Recipients: ${recipientStr}` : undefined
                  }
                  style={{
                    backgroundColor: devPttOverrides[channel]
                      ? "#4caf50"
                      : "#333",
                    padding: "8px 16px",
                    border: "none",
                    borderRadius: "4px",
                    color: "white",
                    cursor: "pointer",
                    flex: 1,
                    minWidth: "140px",
                    textAlign: "center",
                    lineHeight: "1.4",
                  }}
                >
                  <div style={{ fontWeight: "bold" }}>
                    {devPttOverrides[channel]
                      ? `Release ${label}`
                      : `Press ${label}`}
                  </div>
                  {(freqStr || recipientStr) && (
                    <div
                      style={{
                        fontSize: "0.75rem",
                        opacity: 0.8,
                        marginTop: "2px",
                      }}
                    >
                      {freqStr && recipientStr
                        ? `${freqStr} · ${recipientStr}`
                        : freqStr || recipientStr}
                    </div>
                  )}
                </button>
              );
            })}
          </div>
        </div>
      )}
    </div>
  );
};

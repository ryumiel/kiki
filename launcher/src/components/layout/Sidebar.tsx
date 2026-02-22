import React from 'react';

export type ViewTab = "dashboard" | "comms" | "telemetry" | "intents" | "settings";

interface SidebarProps {
  activeTab: ViewTab;
  setActiveTab: (tab: ViewTab) => void;
}

export const Sidebar: React.FC<SidebarProps> = ({ activeTab, setActiveTab }) => {
  return (
    <nav className="sidebar-nav">
      <button className={activeTab === "dashboard" ? "active" : ""} onClick={() => setActiveTab("dashboard")}>
        Dashboard
      </button>
      <button className={activeTab === "comms" ? "active" : ""} onClick={() => setActiveTab("comms")}>
        Comms & Transcripts
      </button>
      <button className={activeTab === "telemetry" ? "active" : ""} onClick={() => setActiveTab("telemetry")}>
        Telemetry
      </button>
      <button className={activeTab === "intents" ? "active" : ""} onClick={() => setActiveTab("intents")}>
        Intent Testing
      </button>
      <button className={activeTab === "settings" ? "active" : ""} onClick={() => setActiveTab("settings")}>
        Settings
      </button>
    </nav>
  );
};

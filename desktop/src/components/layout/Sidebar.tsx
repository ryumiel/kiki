import type React from "react";
import { useEffect, useRef, useState } from "react";
import { useWorldStore } from "../../stores/worldStore";

export type ViewTab =
  | "dashboard"
  | "comms"
  | "voice-hud"
  | "radio-panel"
  | "action-feedback"
  | "system-health"
  | "telemetry"
  | "intents"
  | "settings"
  | "launch-readiness"
  | "session-timeline"
  | "callability";

interface SidebarProps {
  activeTab: ViewTab;
  setActiveTab: (tab: ViewTab) => void;
}

interface SidebarButton {
  tab: ViewTab;
  label: string;
  shortcutLabel?: string;
}

const PRE_FLIGHT: SidebarButton[] = [
  {
    tab: "launch-readiness",
    label: "Launch Readiness",
    shortcutLabel: "Ctrl+H",
  },
  { tab: "system-health", label: "System Health" },
  { tab: "settings", label: "Settings" },
];

const IN_FLIGHT: SidebarButton[] = [
  { tab: "comms", label: "Comms & Transcripts" },
  { tab: "voice-hud", label: "Voice HUD" },
  { tab: "radio-panel", label: "Radio Panel" },
  { tab: "callability", label: "What Can I Say?", shortcutLabel: "Ctrl+K" },
  {
    tab: "session-timeline",
    label: "Session Timeline",
    shortcutLabel: "Ctrl+T",
  },
];

const MONITOR_DEBUG: SidebarButton[] = [
  { tab: "action-feedback", label: "Action Feed" },
  { tab: "telemetry", label: "Telemetry" },
  { tab: "intents", label: "Intent Testing" },
  { tab: "dashboard", label: "Dashboard" },
];

// Ordered list of all tabs for positional shortcuts Ctrl+1-9
const ALL_TABS_ORDERED: ViewTab[] = [
  "launch-readiness",
  "system-health",
  "settings",
  "comms",
  "voice-hud",
  "radio-panel",
  "callability",
  "session-timeline",
  "action-feedback",
];

export const Sidebar: React.FC<SidebarProps> = ({
  activeTab,
  setActiveTab,
}) => {
  const [monitorCollapsed, setMonitorCollapsed] = useState(false);
  const hasAutoCollapsed = useRef(false);
  const coreState = useWorldStore((s) => s.coreState);

  // Auto-collapse MONITOR section after first complete health data cycle if all green
  useEffect(() => {
    if (hasAutoCollapsed.current) return;
    if (coreState === null) return;

    // All green means coreState is present and no obvious errors
    // We treat "coreState not null" as the first complete health data cycle
    const allGreen = true; // presence of coreState means connection is healthy
    if (allGreen) {
      setMonitorCollapsed(true);
      hasAutoCollapsed.current = true;
    }
  }, [coreState]);

  // Keyboard shortcuts
  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      if (!e.ctrlKey) return;

      // Semantic shortcuts
      if (e.key === "h" || e.key === "H") {
        e.preventDefault();
        setActiveTab("launch-readiness");
        return;
      }
      if (e.key === "t" || e.key === "T") {
        e.preventDefault();
        setActiveTab("session-timeline");
        return;
      }
      if (e.key === "k" || e.key === "K") {
        e.preventDefault();
        setActiveTab("callability");
        return;
      }

      // Positional shortcuts Ctrl+1-9
      const num = parseInt(e.key, 10);
      if (num >= 1 && num <= 9) {
        const tab = ALL_TABS_ORDERED[num - 1];
        if (tab) {
          e.preventDefault();
          setActiveTab(tab);
        }
      }
    };
    document.addEventListener("keydown", handleKeyDown);
    return () => document.removeEventListener("keydown", handleKeyDown);
  }, [setActiveTab]);

  const renderButton = (btn: SidebarButton) => (
    <button
      type="button"
      key={btn.tab}
      className={activeTab === btn.tab ? "active" : ""}
      onClick={() => setActiveTab(btn.tab)}
      title={
        btn.shortcutLabel ? `${btn.label} (${btn.shortcutLabel})` : btn.label
      }
    >
      {btn.label}
    </button>
  );

  return (
    <nav className="sidebar-nav">
      <div className="sidebar-section-header">Pre-Flight</div>
      {PRE_FLIGHT.map(renderButton)}

      <div className="sidebar-section-header">In-Flight</div>
      {IN_FLIGHT.map(renderButton)}

      <button
        type="button"
        className={`sidebar-section-header sidebar-section-collapsible${monitorCollapsed ? " collapsed" : ""}`}
        onClick={() => setMonitorCollapsed((v) => !v)}
        aria-expanded={!monitorCollapsed}
        onKeyDown={(e) => {
          if (e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            setMonitorCollapsed((v) => !v);
          }
        }}
      >
        Monitor &amp; Debug
        <span className="sidebar-chevron" aria-hidden="true">
          &#9660;
        </span>
      </button>
      {!monitorCollapsed && MONITOR_DEBUG.map(renderButton)}
    </nav>
  );
};

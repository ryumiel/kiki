import type React from "react";
import { useEffect, useState } from "react";

import {
  settingsSections,
  useSettingsNavigation,
} from "../settings/SettingsNavigation";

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
  surfaceVisible?: boolean;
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
  surfaceVisible = true,
}) => {
  const [monitorCollapsed, setMonitorCollapsed] = useState(false);
  const settings = useSettingsNavigation();
  const [settingsExpanded, setSettingsExpanded] = useState(true);
  // Keyboard shortcuts
  useEffect(() => {
    if (!surfaceVisible) return;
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
  }, [setActiveTab, surfaceVisible]);

  const renderButton = (btn: SidebarButton) => (
    <button
      type="button"
      key={btn.tab}
      className={activeTab === btn.tab ? "active" : ""}
      aria-current={activeTab === btn.tab ? "page" : undefined}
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
      {PRE_FLIGHT.filter((btn) => !settings || btn.tab !== "settings").map(
        renderButton,
      )}
      {settings && (
        <>
          <button
            type="button"
            aria-expanded={settingsExpanded}
            className={`sidebar-section-header sidebar-section-collapsible${settingsExpanded ? "" : " collapsed"}`}
            onClick={() => setSettingsExpanded(!settingsExpanded)}
          >
            Settings{" "}
            <span className="sidebar-chevron" aria-hidden="true">
              &#9660;
            </span>
          </button>
          {settingsSections
            .filter(
              (item) => item !== "AI provider" || settings.ProviderControls,
            )
            .filter(
              (item) =>
                settingsExpanded ||
                (activeTab === "settings" && item === settings.section),
            )
            .map((item) => {
              const current =
                activeTab === "settings" && settings.section === item;
              return (
                <button
                  key={item}
                  type="button"
                  className={current ? "active" : ""}
                  aria-current={current ? "page" : undefined}
                  onClick={() => {
                    settings.select(item);
                    setActiveTab("settings");
                  }}
                >
                  {item}
                </button>
              );
            })}
        </>
      )}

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
      {MONITOR_DEBUG.filter(
        (btn) => !monitorCollapsed || btn.tab === activeTab,
      ).map(renderButton)}
    </nav>
  );
};

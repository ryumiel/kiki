import type React from "react";
import { useEffect, useRef } from "react";
import { useUiStore } from "../../stores/uiStore";
import { AudioPttTab } from "../audio/AudioPttTab";
import { SettingsTab } from "../settings/SettingsTab";

interface SettingsViewProps {
  onRioRestart: () => Promise<void>;
}

export const SettingsView: React.FC<SettingsViewProps> = ({ onRioRestart }) => {
  const settingsScrollTarget = useUiStore((s) => s.settingsScrollTarget);
  const setSettingsScrollTarget = useUiStore((s) => s.setSettingsScrollTarget);
  const containerRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!settingsScrollTarget) return;
    const el = document.getElementById(`settings-${settingsScrollTarget}`);
    if (el) {
      el.scrollIntoView({ behavior: "smooth", block: "start" });
    }
    setSettingsScrollTarget(null);
  }, [settingsScrollTarget, setSettingsScrollTarget]);

  return (
    <div className="tab-content settings-view" ref={containerRef}>
      <div id="settings-agent">
        <SettingsTab onRioRestart={onRioRestart} />
      </div>

      <div id="settings-audio" style={{ marginTop: "2rem" }}>
        <AudioPttTab />
      </div>

      {/* PTT section anchor — AudioPttTab renders both audio and PTT controls */}
      <div id="settings-ptt" style={{ marginTop: 0 }} />
    </div>
  );
};

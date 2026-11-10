import type React from "react";
import { useEffect, useRef } from "react";
import type { BootstrapSnapshot } from "../../core/deploymentApi";
import { directSettingsHost } from "../../core/settingsHost";
import { useUiStore } from "../../stores/uiStore";
import { DeploymentSettings } from "../DeploymentSettings";
import { SettingsModule } from "../settings/SettingsModule";

interface SettingsViewProps {
  onRioRestart: () => Promise<void>;
  bootstrap?: BootstrapSnapshot;
  onBootstrap?: (next: BootstrapSnapshot) => void;
}

export const SettingsView: React.FC<SettingsViewProps> = ({
  bootstrap,
  onBootstrap,
}) => {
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
      {bootstrap && onBootstrap && (
        <DeploymentSettings bootstrap={bootstrap} onChange={onBootstrap} />
      )}
      <SettingsModule adapter={directSettingsHost} />
    </div>
  );
};

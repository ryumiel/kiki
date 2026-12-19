import type React from "react";
import { useEffect, useRef, useState } from "react";
import {
  type BootstrapSnapshot,
  restartIntegrationRuntime,
} from "../../core/deploymentApi";
import { useSettingsSession } from "../../core/useSettingsSession";
import { useUiStore } from "../../stores/uiStore";
import { DeploymentSettings } from "../DeploymentSettings";
import { ConversationPromptSettings } from "../settings/ConversationPromptSettings";
import { HostRioPairing } from "../settings/HostRioPairing";
import { MemoryStartup } from "../settings/MemoryStartup";
import { IntegrationSettingsHost } from "../settings/SettingsModule";
import { useSettingsNavigation } from "../settings/SettingsNavigation";

interface SettingsViewProps {
  active: boolean;
  onRioRestart: () => Promise<void>;
  bootstrap?: BootstrapSnapshot;
  onBootstrap?: (next: BootstrapSnapshot) => void;
}

export const SettingsView: React.FC<SettingsViewProps> = ({
  active,
  bootstrap,
  onBootstrap,
}) => {
  const { view } = useSettingsSession(active);
  const settings = useSettingsNavigation();
  const settingsScrollTarget = useUiStore((s) => s.settingsScrollTarget);
  const setSettingsScrollTarget = useUiStore((s) => s.setSettingsScrollTarget);
  const [restartResult, setRestartResult] = useState<string | null>(null);
  const [restarting, setRestarting] = useState(false);
  async function restartRuntime() {
    setRestarting(true);
    try {
      await restartIntegrationRuntime();
      setRestartResult("Runtime startup requested.");
    } catch (error) {
      setRestartResult(String(error));
    } finally {
      setRestarting(false);
    }
  }

  const containerRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!settingsScrollTarget || !view?.adapter) return;
    const section =
      settingsScrollTarget === "ptt" ? "Push-to-talk" : "Audio & speech";
    if (settings && settings.section !== section) {
      settings.select(section);
      return;
    }
    const el = document.getElementById(`settings-${settingsScrollTarget}`);
    if (!el) return;
    el.focus({ preventScroll: true });
    el.scrollIntoView({ behavior: "smooth", block: "start" });
    setSettingsScrollTarget(null);
  }, [settingsScrollTarget, setSettingsScrollTarget, view?.adapter, settings]);

  return (
    <div className="tab-content settings-view" ref={containerRef}>
      {bootstrap && onBootstrap && (
        <DeploymentSettings bootstrap={bootstrap} onChange={onBootstrap} />
      )}
      {view?.adapter && <IntegrationSettingsHost adapter={view.adapter} />}
      {view?.presentation && (
        <div hidden={!!settings && settings.section !== "AI provider"}>
          <ConversationPromptSettings
            key={view.presentation}
            session={view.presentation}
          />
        </div>
      )}
      {view?.error && <p role="status">{view.error}</p>}
      {(!settings || settings.section === "Services & startup") && (
        <>
          {/^(Win|Mac)/.test(navigator.platform) && (
            <>
              {active && !restarting && <MemoryStartup />}
              <HostRioPairing active={active} />
            </>
          )}
          <button
            type="button"
            disabled={restarting}
            onClick={() => void restartRuntime()}
          >
            Restart runtime
          </button>
        </>
      )}
      {restartResult && <p role="status">{restartResult}</p>}
    </div>
  );
};

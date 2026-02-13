import { useState, useEffect } from "react";
import { invoke } from "@tauri-apps/api/core";

interface SettingsTabProps {
  onAgentRestart: () => void;
}

interface Settings {
  dcs: {
    install_path: string | null;
    saved_games_path: string | null;
    auto_detect: boolean;
  };
  services: {
    auto_start: boolean;
    start_on_boot: boolean;
  };
  audio: any;
  ptt: any;
}

export function SettingsTab({ onAgentRestart }: SettingsTabProps) {
  const [apiKey, setApiKey] = useState<string>("");
  const [showKey, setShowKey] = useState<boolean>(false);

  const [dcsInstallPath, setDcsInstallPath] = useState<string>("");
  const [dcsSavedGamesPath, setDcsSavedGamesPath] = useState<string>("");
  const [dcsAutoDetect, setDcsAutoDetect] = useState<boolean>(true);
  const [autoStart, setAutoStart] = useState<boolean>(false);
  const [startOnBoot, setStartOnBoot] = useState<boolean>(false);

  useEffect(() => {
    const loadSettings = async () => {
      try {
        const s = await invoke<Settings>("get_settings");
        setDcsInstallPath(s.dcs.install_path || "");
        setDcsSavedGamesPath(s.dcs.saved_games_path || "");
        setDcsAutoDetect(s.dcs.auto_detect);
        setAutoStart(s.services.auto_start);
        setStartOnBoot(s.services.start_on_boot);
      } catch (e) {
        console.error("Failed to load settings:", e);
      }
    };
    loadSettings();
  }, []);

  const handleSaveApiKey = async () => {
    try {
      await invoke("set_env_value", { key: "xai.api-key", value: apiKey });
      onAgentRestart();
    } catch (e) {
      console.error("Save failed:", e);
    }
  };

  const handleSaveDcs = async () => {
    try {
      const currentSettings = await invoke<Settings>("get_settings");
      const updated = {
        ...currentSettings,
        dcs: {
          install_path: dcsInstallPath || null,
          saved_games_path: dcsSavedGamesPath || null,
          auto_detect: dcsAutoDetect,
        },
      };
      await invoke("save_settings", { settings: updated });
      console.log("DCS settings saved");
    } catch (e) {
      console.error("Failed to save DCS settings:", e);
    }
  };

  const handleSaveServices = async () => {
    try {
      const currentSettings = await invoke<Settings>("get_settings");
      const updated = {
        ...currentSettings,
        services: {
          auto_start: autoStart,
          start_on_boot: startOnBoot,
        },
      };
      await invoke("save_settings", { settings: updated });
      console.log("Service settings saved");
    } catch (e) {
      console.error("Failed to save service settings:", e);
    }
  };

  return (
    <div className="tab-content settings-tab">
      <div className="panel">
        <h2>API Keys</h2>
        <div className="form-group" style={{ marginBottom: '15px' }}>
          <label style={{ display: 'block', marginBottom: '5px' }}>xAI API Key</label>
          <div style={{ display: 'flex', gap: '10px' }}>
            <input
              type={showKey ? "text" : "password"}
              value={apiKey}
              onChange={(e) => setApiKey(e.target.value)}
              style={{
                flex: 1,
                padding: '8px',
                borderRadius: '4px',
                border: '1px solid #555',
                backgroundColor: '#2a2a2a',
                color: '#fff',
              }}
            />
            <button onClick={() => setShowKey(!showKey)}>
              {showKey ? 'Hide' : 'Show'}
            </button>
          </div>
        </div>
        <button onClick={handleSaveApiKey}>Save API Key</button>
      </div>

      <div className="panel" style={{ marginTop: '20px' }}>
        <h2>DCS Settings</h2>
        
        <div className="form-group" style={{ marginBottom: '15px' }}>
          <label style={{ display: 'flex', alignItems: 'center', marginBottom: '5px' }}>
            <input
              type="checkbox"
              checked={dcsAutoDetect}
              onChange={(e) => setDcsAutoDetect(e.target.checked)}
              style={{ marginRight: '8px' }}
            />
            Auto-detect DCS paths
          </label>
        </div>

        <div className="form-group" style={{ marginBottom: '15px' }}>
          <label style={{ display: 'block', marginBottom: '5px' }}>Install Path</label>
          <input
            type="text"
            value={dcsInstallPath}
            onChange={(e) => setDcsInstallPath(e.target.value)}
            disabled={dcsAutoDetect}
            placeholder="C:\Program Files\Eagle Dynamics\DCS World"
            style={{
              width: '100%',
              padding: '8px',
              borderRadius: '4px',
              border: '1px solid #555',
              backgroundColor: dcsAutoDetect ? '#1a1a1a' : '#2a2a2a',
              color: dcsAutoDetect ? '#666' : '#fff',
              opacity: dcsAutoDetect ? 0.6 : 1,
            }}
          />
        </div>

        <div className="form-group" style={{ marginBottom: '15px' }}>
          <label style={{ display: 'block', marginBottom: '5px' }}>Saved Games Path</label>
          <input
            type="text"
            value={dcsSavedGamesPath}
            onChange={(e) => setDcsSavedGamesPath(e.target.value)}
            disabled={dcsAutoDetect}
            placeholder="C:\Users\YourName\Saved Games\DCS"
            style={{
              width: '100%',
              padding: '8px',
              borderRadius: '4px',
              border: '1px solid #555',
              backgroundColor: dcsAutoDetect ? '#1a1a1a' : '#2a2a2a',
              color: dcsAutoDetect ? '#666' : '#fff',
              opacity: dcsAutoDetect ? 0.6 : 1,
            }}
          />
        </div>

        <button onClick={handleSaveDcs}>Save DCS Settings</button>
      </div>

      <div className="panel" style={{ marginTop: '20px' }}>
        <h2>Service Settings</h2>
        
        <div className="form-group" style={{ marginBottom: '15px' }}>
          <label style={{ display: 'flex', alignItems: 'center' }}>
            <input
              type="checkbox"
              checked={autoStart}
              onChange={(e) => setAutoStart(e.target.checked)}
              style={{ marginRight: '8px' }}
            />
            Auto-start agent on app launch
          </label>
        </div>

        <div className="form-group" style={{ marginBottom: '15px' }}>
          <label style={{ display: 'flex', alignItems: 'center' }}>
            <input
              type="checkbox"
              checked={startOnBoot}
              onChange={(e) => setStartOnBoot(e.target.checked)}
              style={{ marginRight: '8px' }}
            />
            Start on system boot
          </label>
        </div>

        <button onClick={handleSaveServices}>Save Service Settings</button>
      </div>
    </div>
  );
}

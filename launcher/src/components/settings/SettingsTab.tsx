import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";

interface SettingsTabProps {
  onAgentRestart: () => void;
}

export function SettingsTab({ onAgentRestart }: SettingsTabProps) {
  const [apiKey, setApiKey] = useState<string>("");
  const [showKey, setShowKey] = useState<boolean>(false);

  const handleSave = async () => {
    try {
      await invoke("set_env_value", { key: "xai.api-key", value: apiKey });
      onAgentRestart();
    } catch (e) {
      console.error("Save failed:", e);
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
        <button onClick={handleSave}>Save</button>
      </div>
    </div>
  );
}

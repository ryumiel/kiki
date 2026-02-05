import { useState, useEffect } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Overlay } from "./components/overlay";
import * as coreApi from "./core/coreApi";
import "./App.css";

// Interfaces matching Rust structs
interface ScriptsStatus {
  vaicom_installed: boolean;
}

interface DcsInfo {
  installed: boolean;
  install_path: string | null;
  version: string | null;
  branch: string | null;
  scripts_status: ScriptsStatus;
}

interface AudioDevice {
  id: string;
  name: string;
  is_default: boolean;
}

interface AudioCaptureStatus {
  is_running: boolean;
  is_ptt_active: boolean;
  device_name: string | null;
}

interface PttBindingData {
  binding_type: "Keyboard" | "Mouse";
  key_code: number;
  display_name: string;
}

interface PttState {
  is_pressed: boolean;
  binding: PttBindingData | null;
  is_listening: boolean;
}

interface AudioSettings {
  input_device: string | null;
  output_device: string | null;
  input_volume: number;
  output_volume: number;
}

interface PttBinding {
  binding_type: string;
  key: string;
}

interface PttSettings {
  enabled: boolean;
  binding: PttBinding | null;
}

interface DcsSettings {
  install_path: string | null;
  saved_games_path: string | null;
  auto_detect: boolean;
}

interface ServiceSettings {
  auto_start: boolean;
  start_on_boot: boolean;
}

interface ProcessStatus {
  name: string;
  state: "Stopped" | "Starting" | "Running" | "Stopping" | { Failed: string };
  pid: number | null;
  uptime_seconds: number | null;
}

interface Settings {
  version: number;
  settings_folder: string | null;
  audio: AudioSettings;
  ptt: PttSettings;
  dcs: DcsSettings;
  services: ServiceSettings;
}

type Tab = "status" | "settings" | "dcs" | "audio" | "overlay";

function App() {
  const [activeTab, setActiveTab] = useState<Tab>("status");
  const [overlayState, setOverlayState] = useState<{message: string, timestamp: number, duration?: number} | null>(null);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    
    listen<{message: string, duration?: number}>('overlay-trigger', (event) => {
      setOverlayState({
        message: event.payload.message,
        duration: event.payload.duration,
        timestamp: Date.now()
      });
    }).then(u => unlisten = u);

    return () => {
      if (unlisten) unlisten();
    };
  }, []);

  const [settings, setSettings] = useState<Settings | null>(null);
  const [dcsInfo, setDcsInfo] = useState<DcsInfo | null>(null);
  const [processStatus, setProcessStatus] = useState<ProcessStatus[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [installing, setInstalling] = useState(false);
  const [restoring, setRestoring] = useState(false);
  const [scriptStatus, setScriptStatus] = useState<{success: boolean, message: string} | null>(null);
  
  const [inputDevices, setInputDevices] = useState<AudioDevice[]>([]);
  const [selectedDevice, setSelectedDevice] = useState<string | null>(null);
  const [audioCaptureStatus, setAudioCaptureStatus] = useState<AudioCaptureStatus | null>(null);
  const [pttState, setPttState] = useState<PttState | null>(null);
  const [coreState, setCoreState] = useState<unknown | null>(null);
  const [coreConnected, setCoreConnected] = useState(false);

  const handleInstall = async () => {
    setInstalling(true);
    setScriptStatus(null);
    try {
      await invoke("install_vaicom_scripts");
      setScriptStatus({ success: true, message: "Scripts installed successfully." });
      const updatedInfo = await invoke<DcsInfo>("detect_dcs");
      setDcsInfo(updatedInfo);
    } catch (e) {
        setScriptStatus({ 
            success: false, 
            message: `Installation failed: ${typeof e === 'string' ? e : JSON.stringify(e)}` 
        });
    } finally {
      setInstalling(false);
    }
  };

  const handleRestore = async () => {
    setRestoring(true);
    setScriptStatus(null);
    try {
      await invoke("restore_dcs_scripts");
      setScriptStatus({ success: true, message: "Original scripts restored." });
      const updatedInfo = await invoke<DcsInfo>("detect_dcs");
      setDcsInfo(updatedInfo);
    } catch (e) {
      setScriptStatus({ 
          success: false, 
          message: `Restore failed: ${typeof e === 'string' ? e : JSON.stringify(e)}` 
      });
    } finally {
      setRestoring(false);
    }
  };

  useEffect(() => {
    const interval = setInterval(async () => {
      try {
        const status = await invoke<ProcessStatus[]>("get_process_status");
        setProcessStatus(status);
      } catch (e) {
        console.error("Failed to get process status:", e);
      }
    }, 2000);
    return () => clearInterval(interval);
  }, []);

  useEffect(() => {
    let cancelled = false;

    const pollCoreApi = async () => {
      try {
        const [health, state] = await Promise.all([
          coreApi.getHealth(),
          coreApi.getState(),
        ]);
        if (cancelled) return;
        void health;
        setCoreState(state);
        setCoreConnected(true);
      } catch {
        if (cancelled) return;
        setCoreConnected(false);
        setCoreState(null);
      }
    };

    pollCoreApi();
    const interval = setInterval(pollCoreApi, 2000);
    return () => {
      cancelled = true;
      clearInterval(interval);
    };
  }, []);

  useEffect(() => {
    async function loadData() {
      try {
        const [loadedSettings, loadedDcsInfo, devices] = await Promise.all([
          invoke<Settings>("get_settings"),
          invoke<DcsInfo>("detect_dcs"),
          invoke<AudioDevice[]>("get_input_devices"),
        ]);
        setSettings(loadedSettings);
        setDcsInfo(loadedDcsInfo);
        setInputDevices(devices);
        const defaultDevice = devices.find(d => d.is_default);
        if (defaultDevice) {
          setSelectedDevice(defaultDevice.id);
        }
      } catch (e) {
        console.error("Failed to load data:", e);
        setError(typeof e === "string" ? e : "Unknown error loading data");
      } finally {
        setLoading(false);
      }
    }
    loadData();
  }, []);

  useEffect(() => {
    if (activeTab !== "audio") return;
    
    const interval = setInterval(async () => {
      try {
        const [captureStatus, ptt] = await Promise.all([
          invoke<AudioCaptureStatus>("get_audio_capture_status"),
          invoke<PttState>("get_ptt_state"),
        ]);
        setAudioCaptureStatus(captureStatus);
        setPttState(ptt);
        
        if (ptt.is_listening) {
          const captured = await invoke<PttBindingData | null>("poll_captured_binding");
          if (captured) {
            await invoke("set_ptt_binding", { binding: captured });
            const updatedPtt = await invoke<PttState>("get_ptt_state");
            setPttState(updatedPtt);
          }
        }
      } catch (e) {
        console.error("Failed to get audio/PTT status:", e);
      }
    }, 200);
    return () => clearInterval(interval);
  }, [activeTab]);

  const formatUptime = (seconds: number) => {
    const h = Math.floor(seconds / 3600);
    const m = Math.floor((seconds % 3600) / 60);
    const s = seconds % 60;
    if (h > 0) return `${h}h ${m}m ${s}s`;
    return `${m}m ${s}s`;
  };

  const renderStatusTab = () => {
    const renderProcessRow = (label: string, name: string, startCmd: string, stopCmd: string) => {
      const proc = processStatus.find(p => p.name === name);
      let statusText = "Unknown";
      let statusClass = "unknown";
      let isRunning = false;
      let isStarting = false;

      if (proc) {
        if (typeof proc.state === 'string') {
          statusText = proc.state;
          if (proc.state === "Running") {
            statusClass = "ok";
            isRunning = true;
          } else if (proc.state === "Starting") {
            statusClass = "warning";
            isStarting = true;
          } else if (proc.state === "Stopped") {
            statusClass = "stopped";
          } else {
            statusClass = "warning";
          }
        } else if ('Failed' in proc.state) {
          statusText = `Failed: ${proc.state.Failed}`;
          statusClass = "error";
        }
      }

      return (
        <div className="process-item">
          <div className="process-details">
            <span className="label">{label}</span>
            <div className="status-line">
              <span className={`value ${statusClass}`}>{statusText}</span>
              {proc?.pid ? <span className="meta">PID: {proc.pid}</span> : null}
              {proc?.uptime_seconds ? <span className="meta">Up: {formatUptime(proc.uptime_seconds)}</span> : null}
            </div>
          </div>
          <div className="process-controls">
            <button 
              className="control-btn start" 
              onClick={() => invoke(startCmd)}
              disabled={isRunning || isStarting}
            >
              Start
            </button>
            <button 
              className="control-btn stop" 
              onClick={() => invoke(stopCmd)}
              disabled={!isRunning}
            >
              Stop
            </button>
          </div>
        </div>
      );
    };

    return (
      <div className="tab-content status-tab">
        <div className="panel status-panel">
          <h2>System Status</h2>
          <div className="status-grid">
            <div className="status-item">
              <span className="label">DCS Installation</span>
              <span className={`value ${dcsInfo?.installed ? "ok" : "error"}`}>
                {dcsInfo?.installed ? "Detected" : "Not Found"}
              </span>
            </div>
            <div className="status-item">
              <span className="label">Core HTTP API</span>
              <span className={`value ${coreConnected ? "ok" : "error"}`}>
                {coreConnected ? "Connected" : "Disconnected"}
              </span>
            </div>
            {dcsInfo?.installed && (
              <>
                <div className="status-item">
                  <span className="label">Version</span>
                  <span className="value">{dcsInfo?.version || "Unknown"}</span>
                </div>
                <div className="status-item">
                  <span className="label">Branch</span>
                  <span className="value">{dcsInfo?.branch || "Unknown"}</span>
                </div>
                <div className="status-item">
                  <span className="label">VAICOM Scripts</span>
                  <span className={`value ${dcsInfo?.scripts_status.vaicom_installed ? "ok" : "warning"}`}>
                    {dcsInfo?.scripts_status.vaicom_installed ? "Installed" : "Not Found"}
                  </span>
                </div>
              </>
            )}
          </div>
        </div>
        
        <div className="panel services-panel">
          <h2>Services</h2>
          <div className="process-list">
            {renderProcessRow("Core Service", "Core", "start_core", "stop_core")}
            {renderProcessRow("Agent Service", "Agent", "start_agent", "stop_agent")}
          </div>
        </div>

        <div className="panel">
          <h2>Core State</h2>
          {coreConnected && coreState ? (
            <pre className="code-block">
              {JSON.stringify(coreState, null, 2)}
            </pre>
          ) : (
            <p className="placeholder">Core API disconnected.</p>
          )}
        </div>
      </div>
    );
  };

  const renderSettingsTab = () => (
    <div className="tab-content settings-tab">
      <h2>Settings</h2>
      {settings ? (
        <pre className="code-block">
          {JSON.stringify(settings, null, 2)}
        </pre>
      ) : (
        <p>No settings loaded.</p>
      )}
    </div>
  );

  const renderDcsTab = () => (
    <div className="tab-content dcs-tab">
      <h2>DCS Integration</h2>
      <div className="panel">
        <h3>Paths</h3>
        <p><strong>Install Path:</strong> {dcsInfo?.install_path || "Not detected"}</p>
        <p><strong>Scripts Status:</strong> {dcsInfo?.scripts_status.vaicom_installed ? "Ready" : "Missing VAICOM scripts"}</p>
      </div>

      <div className="panel">
        <h3>Script Management</h3>
        <div className="warning-box" style={{ 
            backgroundColor: '#3b2e04', 
            color: '#ffd700', 
            padding: '10px', 
            borderRadius: '4px',
            marginBottom: '15px',
            border: '1px solid #7a6009'
        }}>
          ⚠️ <strong>Admin Privileges Required:</strong> Installing scripts will trigger a Windows UAC prompt to allow file modifications in the DCS directory.
        </div>
        
        <div className="button-group" style={{ display: 'flex', gap: '10px', marginBottom: '15px' }}>
          <button 
            className="control-btn start"
            onClick={handleInstall}
            disabled={!dcsInfo?.installed || installing || restoring}
            style={{ opacity: (!dcsInfo?.installed || installing || restoring) ? 0.6 : 1 }}
          >
            {installing ? 'Installing...' : 'Install VAICOM Scripts'}
          </button>
          <button 
            className="control-btn stop"
            onClick={handleRestore}
            disabled={!dcsInfo?.installed || restoring || installing}
             style={{ opacity: (!dcsInfo?.installed || restoring || installing) ? 0.6 : 1 }}
          >
            {restoring ? 'Restoring...' : 'Restore Original Scripts'}
          </button>
        </div>

        {scriptStatus && (
          <div className={`status-message ${scriptStatus.success ? 'ok' : 'error'}`} style={{
              padding: '10px',
              borderRadius: '4px',
              backgroundColor: scriptStatus.success ? 'rgba(40, 167, 69, 0.2)' : 'rgba(220, 53, 69, 0.2)',
              color: scriptStatus.success ? '#28a745' : '#dc3545',
              border: `1px solid ${scriptStatus.success ? '#28a745' : '#dc3545'}`
          }}>
            {scriptStatus.message}
          </div>
        )}
      </div>
    </div>
  );

  const renderAudioTab = () => {
    const handleStartCapture = async () => {
      try {
        await invoke("start_audio_capture", { deviceName: selectedDevice });
      } catch (e) {
        console.error("Failed to start audio capture:", e);
      }
    };

    const handleStopCapture = async () => {
      try {
        await invoke("stop_audio_capture");
      } catch (e) {
        console.error("Failed to stop audio capture:", e);
      }
    };

    const handleStartListening = async () => {
      try {
        await invoke("start_ptt_listening");
      } catch (e) {
        console.error("Failed to start PTT listening:", e);
      }
    };

    const handleClearBinding = async () => {
      try {
        await invoke("set_ptt_binding", { binding: null });
        const updatedPtt = await invoke<PttState>("get_ptt_state");
        setPttState(updatedPtt);
      } catch (e) {
        console.error("Failed to clear PTT binding:", e);
      }
    };

    return (
      <div className="tab-content audio-tab">
        <div className="panel">
          <h2>Audio Input</h2>
          <div className="form-group" style={{ marginBottom: '15px' }}>
            <label style={{ display: 'block', marginBottom: '5px' }}>Input Device</label>
            <select
              value={selectedDevice || ''}
              onChange={(e) => setSelectedDevice(e.target.value || null)}
              style={{
                width: '100%',
                padding: '8px',
                borderRadius: '4px',
                border: '1px solid #555',
                backgroundColor: '#2a2a2a',
                color: '#fff',
              }}
            >
              {inputDevices.map((device) => (
                <option key={device.id} value={device.id}>
                  {device.name} {device.is_default ? '(Default)' : ''}
                </option>
              ))}
            </select>
          </div>

          <div className="status-grid" style={{ marginBottom: '15px' }}>
            <div className="status-item">
              <span className="label">Capture Status</span>
              <span className={`value ${audioCaptureStatus?.is_running ? 'ok' : 'stopped'}`}>
                {audioCaptureStatus?.is_running ? 'Running' : 'Stopped'}
              </span>
            </div>
            {audioCaptureStatus?.is_running && (
              <div className="status-item">
                <span className="label">Active Device</span>
                <span className="value">{audioCaptureStatus.device_name || 'Unknown'}</span>
              </div>
            )}
            <div className="status-item">
              <span className="label">PTT Active</span>
              <span className={`value ${audioCaptureStatus?.is_ptt_active ? 'ok' : 'stopped'}`}>
                {audioCaptureStatus?.is_ptt_active ? 'Yes' : 'No'}
              </span>
            </div>
          </div>

          <div className="button-group" style={{ display: 'flex', gap: '10px' }}>
            <button
              className="control-btn start"
              onClick={handleStartCapture}
              disabled={audioCaptureStatus?.is_running}
              style={{ opacity: audioCaptureStatus?.is_running ? 0.6 : 1 }}
            >
              Start Capture
            </button>
            <button
              className="control-btn stop"
              onClick={handleStopCapture}
              disabled={!audioCaptureStatus?.is_running}
              style={{ opacity: !audioCaptureStatus?.is_running ? 0.6 : 1 }}
            >
              Stop Capture
            </button>
          </div>
        </div>

        <div className="panel" style={{ marginTop: '20px' }}>
          <h2>Push-To-Talk</h2>
          <div className="status-grid" style={{ marginBottom: '15px' }}>
            <div className="status-item">
              <span className="label">Current Binding</span>
              <span className="value">
                {pttState?.binding?.display_name || 'Not Set'}
              </span>
            </div>
            <div className="status-item">
              <span className="label">PTT Pressed</span>
              <span className={`value ${pttState?.is_pressed ? 'ok' : 'stopped'}`}>
                {pttState?.is_pressed ? 'Yes' : 'No'}
              </span>
            </div>
          </div>

          {pttState?.is_listening && (
            <div style={{
              padding: '15px',
              backgroundColor: 'rgba(255, 193, 7, 0.2)',
              border: '1px solid #ffc107',
              borderRadius: '4px',
              marginBottom: '15px',
              textAlign: 'center',
            }}>
              Press any key or mouse button (Mouse4/Mouse5) to set as PTT...
            </div>
          )}

          <div className="button-group" style={{ display: 'flex', gap: '10px' }}>
            <button
              className="control-btn start"
              onClick={handleStartListening}
              disabled={pttState?.is_listening}
              style={{ opacity: pttState?.is_listening ? 0.6 : 1 }}
            >
              Set PTT Key
            </button>
            <button
              className="control-btn stop"
              onClick={handleClearBinding}
              disabled={!pttState?.binding}
              style={{ opacity: !pttState?.binding ? 0.6 : 1 }}
            >
              Clear Binding
            </button>
          </div>
        </div>
      </div>
    );
  };

  const renderOverlayTab = () => (
    <div className="tab-content overlay-tab">
      <h2>Debug Overlay</h2>
      <p className="placeholder">Overlay configuration placeholder.</p>
    </div>
  );

  if (loading) {
    return <div className="loading-screen">Loading Jarvis...</div>;
  }

  if (error) {
    return <div className="error-screen">Error: {error}</div>;
  }

  return (
    <main className="container">
      <header className="app-header">
        <h1>Jarvis Launcher</h1>
        <div className="version-tag">MVP</div>
      </header>

      <nav className="tab-nav">
        <button 
          className={activeTab === "status" ? "active" : ""} 
          onClick={() => setActiveTab("status")}
        >
          Status
        </button>
        <button 
          className={activeTab === "settings" ? "active" : ""} 
          onClick={() => setActiveTab("settings")}
        >
          Settings
        </button>
        <button 
          className={activeTab === "dcs" ? "active" : ""} 
          onClick={() => setActiveTab("dcs")}
        >
          DCS Scripts
        </button>
        <button 
          className={activeTab === "audio" ? "active" : ""} 
          onClick={() => setActiveTab("audio")}
        >
          Audio & PTT
        </button>
        <button 
          className={activeTab === "overlay" ? "active" : ""} 
          onClick={() => setActiveTab("overlay")}
        >
          Debug Overlay
        </button>
      </nav>

      <div className="content-area">
        {activeTab === "status" && renderStatusTab()}
        {activeTab === "settings" && renderSettingsTab()}
        {activeTab === "dcs" && renderDcsTab()}
        {activeTab === "audio" && renderAudioTab()}
        {activeTab === "overlay" && renderOverlayTab()}
      </div>

      {overlayState && (
        <Overlay 
          message={overlayState.message} 
          duration={overlayState.duration} 
          timestamp={overlayState.timestamp} 
        />
      )}
    </main>
  );
}

export default App;

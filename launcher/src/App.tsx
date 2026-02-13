import React, { useState, useEffect } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getVersion } from "@tauri-apps/api/app";
import { Overlay } from "./components/overlay";
import { SettingsTab } from "./components/settings/SettingsTab";
import * as coreApi from "./core/coreApi";
import { getNextMsgId, updateTranscriptMessages } from "./lib/transcript-dedup";
import type { LogMessage, TranscriptPayload } from "./lib/transcript-dedup";
import "./App.css";

// Interfaces matching Rust structs
interface CoreState {
  dcs: {
    connected: boolean;
  };
  vaicom: {
    enabled: boolean;
    connected: boolean;
  };
  agent: {
    connected: boolean;
  };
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

// ── PTT Types ──

export type PttChannel = 
  | "Radio1"
  | "Radio2"
  | "Ics"
  | "JarvisDirect"
  | "ReservedMp";

export interface JoystickButton {
  device_uuid: string | null;
  device_name: string;
  button_code: number;
}

export interface PttBinding {
  button: JoystickButton;
  display_name: string;
}

export interface PttState {
  active_channel: PttChannel | null;
  bindings: Record<PttChannel, PttBinding>;
  is_listening: boolean;
  listening_channel: PttChannel | null;
}

interface AudioSettings {
  input_device: string | null;
  output_device: string | null;
  input_volume: number;
  output_volume: number;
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

type Tab = "status" | "settings" | "audio" | "overlay";

function App() {
  const [activeTab, setActiveTab] = useState<Tab>("status");
  const [overlayState, setOverlayState] = useState<{message: string, timestamp: number, duration?: number} | null>(null);
  const [messages, setMessages] = useState<LogMessage[]>([]);
  const [agentStatus, setAgentStatus] = useState<"idle" | "listening" | "processing" | "responding">("idle");

  useEffect(() => {
    let cancelled = false;
    const unlisteners: (() => void)[] = [];

    const safeSubscribe = <T,>(
      eventName: string,
      handler: (event: { payload: T }) => void,
    ) => {
      listen<T>(eventName, (event) => {
        if (!cancelled) handler(event);
      }).then(unlisten => {
        if (cancelled) {
          unlisten();
        } else {
          unlisteners.push(unlisten);
        }
      });
    };

    safeSubscribe<{message: string, duration?: number}>('overlay-trigger', (event) => {
      setOverlayState({
        message: event.payload.message,
        duration: event.payload.duration,
        timestamp: Date.now()
      });
      
      setMessages(prev => {
        const newMsg: LogMessage = {
          id: getNextMsgId(),
          timestamp: Date.now(),
          speaker: "System",
          text: event.payload.message,
          isFinal: true
        };
        const updated = [...prev, newMsg];
        if (updated.length > 100) updated.shift();
        return updated;
      });
    });

    safeSubscribe<TranscriptPayload>('transcript-event', (event) => {
      setMessages(prev => updateTranscriptMessages(prev, event.payload));
    });

    safeSubscribe<{ state: "idle" | "listening" | "processing" | "responding" }>('agent-status', (event) => {
      const { state } = event.payload;
      setAgentStatus(state);
      
      setMessages(prev => {
        const updated = [...prev];
        const lastMsg = updated[updated.length - 1];
        
        if (lastMsg?.isStatus) {
            updated.pop();
        }

        if (state === "listening") {
            updated.push({
                id: getNextMsgId(),
                timestamp: Date.now(),
                speaker: "System",
                text: "Listening...",
                isFinal: false,
                isStatus: true
            });
        } else if (state === "processing") {
             updated.push({
                id: getNextMsgId(),
                timestamp: Date.now(),
                speaker: "Jarvis",
                text: "Thinking...",
                isFinal: false,
                isStatus: true
            });
        } else if (state === "responding") {
            const currentLast = updated[updated.length - 1];
            if (!currentLast || currentLast.speaker !== "Jarvis" || currentLast.isStatus) {
                 updated.push({
                    id: getNextMsgId(),
                    timestamp: Date.now(),
                    speaker: "Jarvis",
                    text: "Responding...",
                    isFinal: false,
                    isStatus: true
                });
            }
        }
        
        if (updated.length > 100) updated.shift();
        return updated;
      });
    });

    return () => {
      cancelled = true;
      unlisteners.forEach(u => u());
    };
  }, []);


  // @ts-ignore - settings will be used in Task 7 (DCS/Services settings)
  const [settings, setSettings] = useState<Settings | null>(null);
  const [processStatus, setProcessStatus] = useState<ProcessStatus[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  
  const [inputDevices, setInputDevices] = useState<AudioDevice[]>([]);
  const [selectedDevice, setSelectedDevice] = useState<string | null>(null);
  const [outputDevices, setOutputDevices] = useState<AudioDevice[]>([]);
  const [selectedOutputDevice, setSelectedOutputDevice] = useState<string | null>(null);
  const [audioCaptureStatus, setAudioCaptureStatus] = useState<AudioCaptureStatus | null>(null);
  const [pttState, setPttState] = useState<PttState | null>(null);
  const [coreState, setCoreState] = useState<CoreState | null>(null);
  const [coreConnected, setCoreConnected] = useState(false);
  const [appVersion, setAppVersion] = useState("");
  const [appMode, setAppMode] = useState("");

  // Dev controls: simulate holding PTT buttons via UI toggles
  const [devPttOverrides, setDevPttOverrides] = useState<Record<PttChannel, boolean>>({
    Radio1: false,
    Radio2: false,
    Ics: false,
    JarvisDirect: false,
    ReservedMp: false,
  });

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
        setCoreState(state as CoreState);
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
        const [loadedSettings, devices, outDevices] = await Promise.all([
          invoke<Settings>("get_settings"),
          invoke<AudioDevice[]>("get_input_devices"),
          invoke<AudioDevice[]>("get_output_devices"),
        ]);
        setSettings(loadedSettings);
        setInputDevices(devices);
        const defaultDevice = devices.find(d => d.is_default);
        if (defaultDevice) {
          setSelectedDevice(defaultDevice.id);
        }

        setOutputDevices(outDevices);
        const defaultOutput = outDevices.find(d => d.is_default);
        if (defaultOutput) {
          setSelectedOutputDevice(defaultOutput.id);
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
    if (activeTab !== "audio" && activeTab !== "overlay") return;
    
    const interval = setInterval(async () => {
      try {
        const [captureStatus, ptt] = await Promise.all([
          invoke<AudioCaptureStatus>("get_audio_capture_status"),
          invoke<PttState>("get_ptt_state"),
        ]);
        setAudioCaptureStatus(captureStatus);
        setPttState(ptt);
        
        if (ptt.is_listening && ptt.listening_channel) {
          const captured = await invoke<PttBinding | null>("poll_captured_binding");
          if (captured) {
            await invoke("set_ptt_binding", { channel: ptt.listening_channel, binding: captured });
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

  useEffect(() => {
    const fetchVersionAndMode = async () => {
      try {
        const version = await getVersion();
        setAppVersion(version);
      } catch (e) {
        console.error("Failed to get app version:", e);
        setAppVersion("");
      }

      try {
        const mode = await invoke<string>("get_app_mode");
        setAppMode(mode);
      } catch (e) {
        console.error("Failed to get app mode:", e);
        setAppMode("");
      }
    };

    fetchVersionAndMode();
  }, []);

  const formatUptime = (seconds: number) => {
    const h = Math.floor(seconds / 3600);
    const m = Math.floor((seconds % 3600) / 60);
    const s = seconds % 60;
    if (h > 0) return `${h}h ${m}m ${s}s`;
    return `${m}m ${s}s`;
  };

  const renderStatusTab = () => {
    const dcsConnected = coreState?.dcs?.connected ?? false;
    const vaicomEnabled = coreState?.vaicom?.enabled ?? false;
    const vaicomConnected = coreState?.vaicom?.connected ?? false;
    const dcsStatusLabel = coreConnected ? (dcsConnected ? "Connected" : "Disconnected") : "Unknown";
    const dcsStatusClass = coreConnected ? (dcsConnected ? "ok" : "error") : "warning";
    const vaicomStatusLabel = coreConnected
      ? (vaicomConnected ? "Connected" : vaicomEnabled ? "Enabled" : "Disabled")
      : "Unknown";
    const vaicomStatusClass = coreConnected
      ? (vaicomConnected ? "ok" : vaicomEnabled ? "warning" : "error")
      : "warning";
    const agentConnected = coreState?.agent?.connected ?? false;
    const agentStatusLabel = coreConnected ? (agentConnected ? "Connected" : "Disconnected") : "Unknown";
    const agentStatusClass = coreConnected ? (agentConnected ? "ok" : "error") : "warning";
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
    void renderProcessRow;

    const renderCoreServiceRow = () => {
      const proc = processStatus.find(p => p.name === "Core");
      let statusText = "Running (in-process)";
      let statusClass = "ok";

      if (proc) {
        if (typeof proc.state === 'string') {
          if (proc.state === "Running") {
            statusText = "Running (in-process)";
            statusClass = "ok";
          } else if (proc.state === "Stopped") {
            statusText = "Running (in-process)";
            statusClass = "ok";
          } else {
            statusText = "Running (in-process)";
            statusClass = "ok";
          }
        } else if ('Failed' in proc.state) {
          statusText = "Running (in-process)";
          statusClass = "ok";
        }
      }

      return (
        <div className="process-item">
          <div className="process-details">
            <span className="label">Core Service</span>
            <div className="status-line">
              <span className={`value ${statusClass}`}>{statusText}</span>
              {proc?.pid ? <span className="meta">PID: {proc.pid}</span> : null}
              {proc?.uptime_seconds ? <span className="meta">Up: {formatUptime(proc.uptime_seconds)}</span> : null}
            </div>
          </div>
          <div className="process-controls">
            <span className="info-text">No controls (in-process)</span>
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
              <span className="label">DCS Connection</span>
              <span className={`value ${dcsStatusClass}`}>
                {dcsStatusLabel}
              </span>
            </div>
            <div className="status-item">
              <span className="label">Core HTTP API</span>
              <span className={`value ${coreConnected ? "ok" : "error"}`}>
                {coreConnected ? "Connected" : "Disconnected"}
              </span>
            </div>
            <div className="status-item">
              <span className="label">VAICOM</span>
              <span className={`value ${vaicomStatusClass}`}>
                {vaicomStatusLabel}
              </span>
            </div>
          </div>
        </div>
        
        <div className="panel services-panel">
          <h2>Services</h2>
          <div className="process-list">
            {renderCoreServiceRow()}
            <div className="process-item">
              <div className="process-details">
                <span className="label">Agent Service</span>
                <div className="status-line">
                  <span className={`value ${agentStatusClass}`}>{agentStatusLabel}</span>
                </div>
              </div>
              <div className="process-controls">
                <button 
                  className="control-btn start" 
                  onClick={async () => {
                    try {
                      await invoke("start_agent");
                    } catch (e) {
                      console.error("Failed to start agent:", e);
                      setMessages(prev => {
                        const msg: LogMessage = {
                          id: getNextMsgId(),
                          timestamp: Date.now(),
                          speaker: "System",
                          text: `Agent start failed: ${e}`,
                          isFinal: true,
                        };
                        const updated = [...prev, msg];
                        if (updated.length > 100) updated.shift();
                        return updated;
                      });
                    }
                  }}
                >
                  Start
                </button>
                <button 
                  className="control-btn stop" 
                  onClick={async () => {
                    try {
                      await invoke("stop_agent");
                    } catch (e) {
                      console.error("Failed to stop agent:", e);
                    }
                  }}
                >
                  Stop
                </button>
              </div>
            </div>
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
    <SettingsTab onAgentRestart={async () => { 
      try {
        await invoke("restart_agent");
      } catch (e) {
        console.error("Failed to restart agent:", e);
      }
    }} />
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

    const handleStartListening = async (channel: PttChannel) => {
      try {
        await invoke("start_ptt_listening", { channel });
      } catch (e) {
        console.error("Failed to start PTT listening:", e);
      }
    };

    const handleClearBinding = async (channel: PttChannel) => {
      try {
        await invoke("set_ptt_binding", { channel, binding: null });
        const updatedPtt = await invoke<PttState>("get_ptt_state");
        setPttState(updatedPtt);
      } catch (e) {
        console.error("Failed to clear PTT binding:", e);
      }
    };

    const handleOutputDeviceChange = async (deviceId: string) => {
      setSelectedOutputDevice(deviceId);
      try {
        await invoke("set_output_device", { deviceName: deviceId });
      } catch (e) {
        console.error("Failed to set output device:", e);
      }
    };

    const pttChannels: PttChannel[] = ["Radio1", "Radio2", "Ics", "JarvisDirect", "ReservedMp"];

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

          <div className="form-group" style={{ marginBottom: '15px' }}>
            <label style={{ display: 'block', marginBottom: '5px' }}>Output Device</label>
            <select
              value={selectedOutputDevice || ''}
              onChange={(e) => handleOutputDeviceChange(e.target.value)}
              style={{
                width: '100%',
                padding: '8px',
                borderRadius: '4px',
                border: '1px solid #555',
                backgroundColor: '#2a2a2a',
                color: '#fff',
              }}
            >
              {outputDevices.map((device) => (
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
          <h2>Push-To-Talk Bindings</h2>

          {pttState?.is_listening && (
            <div style={{
              padding: '15px',
              backgroundColor: 'rgba(255, 193, 7, 0.2)',
              border: '1px solid #ffc107',
              borderRadius: '4px',
              marginBottom: '15px',
              textAlign: 'center',
            }}>
              Listening for input... Press any joystick button.
            </div>
          )}

          <div className="ptt-grid" style={{ display: 'grid', gridTemplateColumns: '1fr 2fr 100px', gap: '10px', alignItems: 'center' }}>
            <div className="grid-header" style={{ fontWeight: 'bold', borderBottom: '1px solid #444', paddingBottom: '5px' }}>Channel</div>
            <div className="grid-header" style={{ fontWeight: 'bold', borderBottom: '1px solid #444', paddingBottom: '5px' }}>Binding</div>
            <div className="grid-header" style={{ fontWeight: 'bold', borderBottom: '1px solid #444', paddingBottom: '5px' }}>Actions</div>

            {pttChannels.map(channel => {
              const binding = pttState?.bindings?.[channel];
              const isListening = pttState?.listening_channel === channel;
              const isActive = pttState?.active_channel === channel || devPttOverrides[channel];
              
              return (
                <React.Fragment key={channel}>
                  <div className={`channel-label ${isActive ? 'active-channel' : ''}`} style={{ 
                    color: isActive ? '#4caf50' : '#ccc',
                    fontWeight: isActive ? 'bold' : 'normal'
                  }}>
                    {channel} {isActive && '(TX)'}
                  </div>
                  <div className="channel-binding" style={{ 
                    fontFamily: 'monospace', 
                    color: binding ? '#fff' : '#666',
                    fontStyle: binding ? 'normal' : 'italic'
                  }}>
                    {isListening ? 'Listening...' : (binding?.display_name || 'No binding')}
                  </div>
                  <div className="channel-actions" style={{ display: 'flex', gap: '5px' }}>
                    {!binding ? (
                      <button 
                        className="control-btn small"
                        onClick={() => handleStartListening(channel)}
                        disabled={pttState?.is_listening}
                        style={{ padding: '2px 8px', fontSize: '12px' }}
                      >
                        Bind
                      </button>
                    ) : (
                      <button 
                        className="control-btn small stop"
                        onClick={() => handleClearBinding(channel)}
                        style={{ padding: '2px 8px', fontSize: '12px' }}
                      >
                        Clear
                      </button>
                    )}
                  </div>
                </React.Fragment>
              );
            })}
          </div>
        </div>
      </div>
    );
  };

  const renderOverlayTab = () => {
    const pttChannels: PttChannel[] = ["Radio1", "Radio2", "Ics", "JarvisDirect", "ReservedMp"];
    // Use Core's agent connection status instead of process manager
    // (agent service is typically started externally, not by launcher)
    const agentConnected = coreState?.agent?.connected ?? false;
    const agentStatusLabel = coreConnected ? (agentConnected ? "Connected" : "Disconnected") : "Unknown";
    const agentStatusClass = coreConnected ? (agentConnected ? "ok" : "error") : "warning";
    
    const toggleDevPtt = async (channel: PttChannel) => {
      const isCurrentlyPressed = devPttOverrides[channel];
      const newState = !isCurrentlyPressed;
      setDevPttOverrides(prev => ({
        ...prev,
        [channel]: newState
      }));
      try {
        await invoke("simulate_ptt", { channel, pressed: newState });
      } catch (e) {
        console.error("Failed to simulate PTT:", e);
      }
    };

    return (
      <div className="tab-content overlay-tab">
        <div className="dashboard-grid">
          {/* Panel 1: Jarvis Message Log */}
          <div className="panel log-panel">
            <div className={`status-bar ${agentConnected ? agentStatus : "disconnected"}`}>
              <div className="status-indicator"></div>
              <div className="status-text">
                {!agentConnected && "Agent Disconnected"}
                {agentConnected && agentStatus === "idle" && "Ready"}
                {agentConnected && agentStatus === "listening" && "Listening..."}
                {agentConnected && agentStatus === "processing" && "Thinking..."}
                {agentConnected && agentStatus === "responding" && "Speaking..."}
              </div>
            </div>
            <h2>Jarvis Message Log</h2>
            <div className="message-log">
              {messages.length === 0 ? (
                <div className="empty-log">No messages yet...</div>
              ) : (
                messages.map((msg, i) => (
                  <div key={msg.id + i} className={`log-entry ${msg.speaker.toLowerCase()} ${msg.isStatus ? 'status-entry' : ''}`}>
                    <span className="timestamp">
                      [{new Date(msg.timestamp).toLocaleTimeString([], {hour12: false, hour: '2-digit', minute:'2-digit', second:'2-digit'})}]
                    </span>
                    <span className={`speaker-badge ${msg.speaker.toLowerCase()}`}>{msg.speaker}</span>
                    <span className="message-text">{msg.text}</span>
                  </div>
                ))
              )}
            </div>
          </div>


          {/* Panel 2: PTT & Audio Status */}
          <div className="panel status-panel">
            <h2>PTT & Audio Status</h2>
            <div className="status-grid">
              <div className="status-item">
                <span className="label">Capture Status</span>
                <span className={`value ${audioCaptureStatus?.is_running ? 'ok' : 'stopped'}`}>
                  {audioCaptureStatus?.is_running ? 'Running' : 'Stopped'}
                </span>
              </div>
              <div className="status-item">
                <span className="label">PTT Active</span>
                <span className={`value ${audioCaptureStatus?.is_ptt_active ? 'ok' : 'stopped'}`}>
                  {audioCaptureStatus?.is_ptt_active ? 'Yes' : 'No'}
                </span>
              </div>
              <div className="status-item">
                <span className="label">Active Channel</span>
                <span className="value">
                  {pttState?.active_channel || 'None'} 
                  {pttState?.active_channel && <span className="tx-indicator"> (TX)</span>}
                </span>
              </div>
              <div className="status-item">
                <span className="label">Input Device</span>
                <span className="value small">{audioCaptureStatus?.device_name || 'None'}</span>
              </div>
              <div className="status-item">
                <span className="label">Output Device</span>
                <span className="value small">
                  {outputDevices.find(d => d.id === selectedOutputDevice)?.name || 'Default'}
                </span>
              </div>
            </div>
          </div>

          {/* Panel 3: Dev PTT Controls */}
          <div className="panel controls-panel">
            <h2>Dev Controls</h2>
            <div className="dev-controls-grid">
              {pttChannels.map(channel => (
                <button
                  key={channel}
                  className={`control-btn ${devPttOverrides[channel] ? 'start' : ''}`}
                  onClick={() => toggleDevPtt(channel)}
                  style={{ 
                    backgroundColor: devPttOverrides[channel] ? '#4caf50' : '#333',
                  }}
                >
                  {devPttOverrides[channel] ? 'Release ' : 'Press '} {channel}
                </button>
              ))}
            </div>
          </div>

          {/* Panel 4: Core State Inspector */}
          <div className="panel state-panel">
            <h2>Core State</h2>
            {coreConnected && coreState ? (
              <div className="core-state-grid">
                <div className="state-row">
                  <span className="key">DCS:</span>
                  <span className={`val ${coreState.dcs.connected ? 'ok' : 'error'}`}>
                    {coreState.dcs.connected ? 'Connected' : 'Disconnected'}
                  </span>
                </div>
                <div className="state-row">
                  <span className="key">VAICOM:</span>
                  <span className={`val ${coreState.vaicom.connected ? 'ok' : 'warning'}`}>
                    {coreState.vaicom.connected ? 'Connected' : (coreState.vaicom.enabled ? 'Enabled' : 'Disabled')}
                  </span>
                </div>
                <div className="state-row">
                  <span className="key">Agent:</span>
                  <span className={`val ${coreState.agent.connected ? 'ok' : 'error'}`}>
                    {coreState.agent.connected ? 'Connected' : 'Disconnected'}
                  </span>
                </div>
              </div>
            ) : (
              <p className="placeholder">Core API disconnected.</p>
            )}
          </div>

          {/* Panel 5: Agent Status */}
          <div className="panel agent-panel">
            <h2>Agent Status</h2>
            <div className="status-grid">
               <div className="status-item">
                <span className="label">Service Status</span>
                <span className={`value ${agentStatusClass}`}>{agentStatusLabel}</span>
              </div>
               <div className="status-item">
                  <span className="label">xAI Connection</span>
                  <span className={`value ${agentConnected ? "ok" : "unknown"}`}>
                    {agentConnected ? "Connected" : "Unknown"}
                  </span>
               </div>
            </div>
          </div>
        </div>
      </div>
    );
  };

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
         <div style={{ display: "flex", alignItems: "center" }}>
           {appVersion && <div className="version-tag">v{appVersion}</div>}
           {appMode === "dev" && <div className="dev-badge">DEV</div>}
         </div>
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

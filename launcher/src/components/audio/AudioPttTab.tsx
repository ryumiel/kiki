import React, { useState, useEffect } from "react";
import { invoke } from "@tauri-apps/api/core";

export type PttTxSlot =
  | "TX1"
  | "TX2"
  | "TX3"
  | "TX4";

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
  active_channel: PttTxSlot | null;
  bindings: Record<PttTxSlot, PttBinding>;
  is_listening: boolean;
  listening_channel: PttTxSlot | null;
}

export interface AudioDevice {
  id: string;
  name: string;
  is_default: boolean;
}

export interface AudioCaptureStatus {
  is_running: boolean;
  is_ptt_active: boolean;
  device_name: string | null;
}

interface AudioPttTabProps {
  inputDevices: AudioDevice[];
  outputDevices: AudioDevice[];
  selectedDevice: string | null;
  setSelectedDevice: (device: string | null) => void;
  selectedOutputDevice: string | null;
  setSelectedOutputDevice: (device: string | null) => void;
  audioCaptureStatus: AudioCaptureStatus | null;
  pttState: PttState | null;
  setPttState: (state: PttState | null) => void;
  devPttOverrides: Record<PttTxSlot, boolean>;
}

interface Settings {
  audio: {
    input_device: string | null;
    output_device: string | null;
    input_volume: number;
    output_volume: number;
    agent_volume?: number;
    sfx_volume?: number;
    system_volume?: number;
  };
  xai?: {
    voice?: string;
  };
}

export function AudioPttTab({
  inputDevices,
  outputDevices,
  selectedDevice,
  setSelectedDevice,
  selectedOutputDevice,
  setSelectedOutputDevice,
  audioCaptureStatus,
  pttState,
  setPttState,
  devPttOverrides,
}: AudioPttTabProps) {
  const [inputVolume, setInputVolume] = useState(70);
  const [outputVolume, setOutputVolume] = useState(80);
  const [agentVolume, setAgentVolume] = useState(100);
  const [sfxVolume, setSfxVolume] = useState(100);
  const [systemVolume, setSystemVolume] = useState(100);
  const [audioLevel, setAudioLevel] = useState(0);
  const [sampleError, setSampleError] = useState<string | null>(null);

  useEffect(() => {
    invoke<Settings>("get_settings").then(settings => {
      if (settings.audio) {
        // Migration guard: if value > 1.0, it was saved from buggy UI in 0-100 scale
        const rawIn = settings.audio.input_volume ?? 0.7;
        const rawOut = settings.audio.output_volume ?? 0.8;
        setInputVolume(rawIn > 1.0 ? Math.round(rawIn) : Math.round(rawIn * 100));
        setOutputVolume(rawOut > 1.0 ? Math.round(rawOut) : Math.round(rawOut * 100));

        setAgentVolume(Math.round((settings.audio.agent_volume ?? 1.0) * 100));
        setSfxVolume(Math.round((settings.audio.sfx_volume ?? 1.0) * 100));
        setSystemVolume(Math.round((settings.audio.system_volume ?? 1.0) * 100));
      }
    }).catch(e => console.error("Failed to load settings:", e));
  }, []);

  useEffect(() => {
    if (!audioCaptureStatus?.is_running) return;
    
    const interval = setInterval(async () => {
      try {
        const level = await invoke<number>("get_audio_input_level");
        setAudioLevel(level);
      } catch (e) {
      }
    }, 50);
    
    return () => clearInterval(interval);
  }, [audioCaptureStatus?.is_running]);

  const handlePlaySample = async () => {
    setSampleError(null);
    try {
      const settings = await invoke<Settings>("get_settings");
      const voiceId = settings.xai?.voice ?? "Sal";
      await invoke("play_voice_sample", {
        voiceId,
        deviceName: selectedOutputDevice
      });
    } catch (e) {
      const errorMsg = String(e);
      setSampleError(errorMsg);
      setTimeout(() => setSampleError(null), 10000);
    }
  };

  const handleSaveAudioSettings = async () => {
    try {
      const settings = await invoke<Settings>("get_settings");
      if (!settings.audio) {
        settings.audio = {
            input_device: selectedDevice,
            output_device: selectedOutputDevice,
            input_volume: inputVolume / 100,
            output_volume: outputVolume / 100,
            agent_volume: agentVolume / 100,
            sfx_volume: sfxVolume / 100,
            system_volume: systemVolume / 100
        };
      } else {
        settings.audio.input_device = selectedDevice;
        settings.audio.output_device = selectedOutputDevice;
        settings.audio.input_volume = inputVolume / 100;
        settings.audio.output_volume = outputVolume / 100;
        settings.audio.agent_volume = agentVolume / 100;
        settings.audio.sfx_volume = sfxVolume / 100;
        settings.audio.system_volume = systemVolume / 100;
      }
      await invoke("save_settings", { settings });
    } catch (e) {
      console.error("Failed to save settings:", e);
    }
  };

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

  const handleStartListening = async (channel: PttTxSlot) => {
    try {
      await invoke("start_ptt_listening", { channel });
    } catch (e) {
      console.error("Failed to start PTT listening:", e);
    }
  };

  const handleClearBinding = async (channel: PttTxSlot) => {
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

  const handleLaneVolumeChange = async (lane: "agent" | "sfx" | "system", value: number) => {
    if (lane === "agent") setAgentVolume(value);
    if (lane === "sfx") setSfxVolume(value);
    if (lane === "system") setSystemVolume(value);

    try {
      await invoke("set_lane_volume", { lane, volume: value / 100.0 });
    } catch (e) {
      console.error(`Failed to set ${lane} volume:`, e);
    }
  };

  const pttChannels: PttTxSlot[] = ["TX1", "TX2", "TX3", "TX4"];
  const pttChannelLabels: Record<PttTxSlot, string> = {
    TX1: "TX1 (Radio 1 / ARC-159)",
    TX2: "TX2 (Radio 2 / ARC-182)",
    TX3: "TX3 (ICS)",
    TX4: "TX4 (System+Agent)",
  };

  return (
    <div className="tab-content audio-tab">
      <div className="panel">
        <h2>Audio Devices</h2>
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
            {inputDevices.map((device, index) => (
              <option key={`${device.id}-${index}`} value={device.id}>
                {device.name} {device.is_default ? '(Default)' : ''}
              </option>
            ))}
          </select>
        </div>

        <div className="form-group" style={{ marginBottom: '15px' }}>
          <label style={{ display: 'block', marginBottom: '5px' }}>Input Volume</label>
          <div style={{ display: 'flex', alignItems: 'center', gap: '10px' }}>
            <input
              type="range"
              min="0"
              max="100"
              value={inputVolume}
              onChange={(e) => setInputVolume(Number(e.target.value))}
              style={{ flex: 1 }}
            />
            <span style={{ minWidth: '40px', textAlign: 'right' }}>{inputVolume}%</span>
          </div>
          {audioCaptureStatus?.is_running && (
            <div style={{ width: "100%", height: "8px", backgroundColor: "#333", borderRadius: "4px", marginTop: "8px" }}>
              <div style={{
                width: `${Math.min(audioLevel * 100, 100)}%`,
                height: "100%",
                backgroundColor: "var(--success, #4caf50)",
                transition: "width 0.1s",
                borderRadius: "4px"
              }} />
            </div>
          )}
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
            {outputDevices.map((device, index) => (
              <option key={`${device.id}-${index}`} value={device.id}>
                {device.name} {device.is_default ? '(Default)' : ''}
              </option>
            ))}
          </select>
        </div>

        <div className="form-group" style={{ marginBottom: '15px' }}>
          <label style={{ display: 'block', marginBottom: '5px' }}>Output Volume</label>
          <div style={{ display: 'flex', alignItems: 'center', gap: '10px' }}>
            <input
              type="range"
              min="0"
              max="100"
              value={outputVolume}
              onChange={(e) => setOutputVolume(Number(e.target.value))}
              style={{ flex: 1 }}
            />
            <span style={{ minWidth: '40px', textAlign: 'right' }}>{outputVolume}%</span>
          </div>
          <button 
            className="control-btn"
            onClick={handlePlaySample} 
            disabled={!selectedOutputDevice}
            style={{ marginTop: '8px', width: '100%', padding: '6px', cursor: 'pointer' }}
          >
            Play Sample
          </button>
          {sampleError && (
            <div style={{ color: '#f44336', fontSize: '12px', marginTop: '4px' }}>
              {sampleError}
            </div>
          )}
        </div>

        <div style={{ marginTop: "20px", marginBottom: "20px", padding: "15px", backgroundColor: "#252525", borderRadius: "8px" }}>
          <h3 style={{ marginTop: 0, marginBottom: "15px" }}>Volume</h3>
          
          <div style={{ marginBottom: "15px" }}>
            <label style={{ display: 'block', marginBottom: '5px' }}>Agent Voice</label>
            <div style={{ display: 'flex', alignItems: 'center', gap: '10px' }}>
              <input
                type="range"
                min="0"
                max="100"
                value={agentVolume}
                onChange={(e) => handleLaneVolumeChange("agent", Number(e.target.value))}
                style={{ flex: 1 }}
              />
              <span style={{ minWidth: '40px', textAlign: 'right' }}>{agentVolume}%</span>
            </div>
          </div>

          <div style={{ marginBottom: "15px" }}>
            <label style={{ display: 'block', marginBottom: '5px' }}>SFX</label>
            <div style={{ display: 'flex', alignItems: 'center', gap: '10px' }}>
              <input
                type="range"
                min="0"
                max="100"
                value={sfxVolume}
                onChange={(e) => handleLaneVolumeChange("sfx", Number(e.target.value))}
                style={{ flex: 1 }}
              />
              <span style={{ minWidth: '40px', textAlign: 'right' }}>{sfxVolume}%</span>
            </div>
          </div>

          <div style={{ marginBottom: "15px" }}>
            <label style={{ display: 'block', marginBottom: '5px' }}>System</label>
            <div style={{ display: 'flex', alignItems: 'center', gap: '10px' }}>
              <input
                type="range"
                min="0"
                max="100"
                value={systemVolume}
                onChange={(e) => handleLaneVolumeChange("system", Number(e.target.value))}
                style={{ flex: 1 }}
              />
              <span style={{ minWidth: '40px', textAlign: 'right' }}>{systemVolume}%</span>
            </div>
          </div>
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

        <div style={{ marginTop: '15px' }}>
           <button className="control-btn" onClick={handleSaveAudioSettings} style={{ width: '100%', padding: '10px', cursor: 'pointer' }}>
             Save Audio Settings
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
                  {pttChannelLabels[channel]} {isActive && '(TX)'}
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
}

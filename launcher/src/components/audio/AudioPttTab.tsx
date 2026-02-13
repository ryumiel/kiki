import React from "react";
import { invoke } from "@tauri-apps/api/core";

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
  devPttOverrides: Record<PttChannel, boolean>;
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
}

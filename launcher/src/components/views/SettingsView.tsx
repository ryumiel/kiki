import React from 'react';
import { SettingsTab } from '../settings/SettingsTab';
import { AudioPttTab } from '../audio/AudioPttTab';
import { AudioDevice, AudioCaptureStatus, PttState, PttChannel } from '../../App';

interface SettingsViewProps {
  onAgentRestart: () => Promise<void>;
  inputDevices: AudioDevice[];
  outputDevices: AudioDevice[];
  selectedDevice: string | null;
  setSelectedDevice: (id: string) => void;
  selectedOutputDevice: string | null;
  setSelectedOutputDevice: (id: string) => void;
  audioCaptureStatus: AudioCaptureStatus | null;
  pttState: PttState | null;
  setPttState: React.Dispatch<React.SetStateAction<PttState | null>>;
  devPttOverrides: Record<PttChannel, boolean>;
  toggleDevPtt: (channel: PttChannel) => Promise<void>;
}

export const SettingsView: React.FC<SettingsViewProps> = ({
  onAgentRestart,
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
  toggleDevPtt
}) => {
  const pttChannels: PttChannel[] = ["Radio1", "Radio2", "Ics", "JarvisDirect", "ReservedMp"];

  return (
    <div className="tab-content settings-view">
      <SettingsTab onAgentRestart={onAgentRestart} />
      
      <div style={{ marginTop: '2rem' }}>
        <AudioPttTab
          inputDevices={inputDevices}
          outputDevices={outputDevices}
          selectedDevice={selectedDevice}
          setSelectedDevice={setSelectedDevice}
          selectedOutputDevice={selectedOutputDevice}
          setSelectedOutputDevice={setSelectedOutputDevice}
          audioCaptureStatus={audioCaptureStatus}
          pttState={pttState}
          setPttState={setPttState}
          devPttOverrides={devPttOverrides}
        />
      </div>

      <div className="panel controls-panel" style={{ marginTop: '2rem' }}>
        <h2>Dev PTT Controls</h2>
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
    </div>
  );
};

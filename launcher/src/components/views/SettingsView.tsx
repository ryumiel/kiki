import React from 'react';
import { SettingsTab } from '../settings/SettingsTab';
import { AudioPttTab } from '../audio/AudioPttTab';

interface SettingsViewProps {
  onAgentRestart: () => Promise<void>;
}

export const SettingsView: React.FC<SettingsViewProps> = ({ onAgentRestart }) => {
  return (
    <div className="tab-content settings-view">
      <SettingsTab onAgentRestart={onAgentRestart} />

      <div style={{ marginTop: '2rem' }}>
        <AudioPttTab />
      </div>
    </div>
  );
};

import React from 'react';
import { UnifiedState } from '../../core/coreApi';

interface GlobalHeaderProps {
  appVersion: string;
  appMode: string;
  coreConnected: boolean;
  coreState: UnifiedState | null;
}

export const GlobalHeader: React.FC<GlobalHeaderProps> = ({ appVersion, appMode, coreConnected, coreState }) => {
  const dcsConnected = coreState?.status?.dcsBios?.connected ?? false;
  const vaicomConnected = coreState?.status?.vaicomState?.connected ?? false;
  const agentConnected = coreState?.status?.agent?.connected ?? false;

  return (
    <header className="global-header">
      <div className="header-brand">
        <h1>Jarvis</h1>
        {appVersion && <span className="version-tag">v{appVersion}</span>}
        {appMode === "dev" && <span className="dev-badge">DEV</span>}
      </div>
      <div className="header-status-pills">
        <div className={`status-pill ${coreConnected ? 'ok' : 'error'}`}>
          Core: {coreConnected ? 'OK' : 'ERR'}
        </div>
        <div className={`status-pill ${dcsConnected ? 'ok' : 'error'}`}>
          DCS: {dcsConnected ? 'OK' : 'ERR'}
        </div>
        <div className={`status-pill ${vaicomConnected ? 'ok' : 'warning'}`}>
          VAICOM: {vaicomConnected ? 'OK' : 'ERR'}
        </div>
        <div className={`status-pill ${agentConnected ? 'ok' : 'error'}`}>
          Agent: {agentConnected ? 'OK' : 'ERR'}
        </div>
      </div>
    </header>
  );
};

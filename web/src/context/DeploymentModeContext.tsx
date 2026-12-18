import { createContext, useContext, useEffect, useState, type ReactNode } from 'react';
import { api } from '../api';
import { modeCopy, readDeploymentMode, type DeploymentMode } from '../deploymentMode';
import { StatusBadge } from '../components/Page';

const DeploymentModeContext = createContext<DeploymentMode>('unknown');

export function DeploymentModeProvider({ children }: { children: ReactNode }) {
  const [mode, setMode] = useState<DeploymentMode>('loading');
  useEffect(() => {
    let active = true;
    const controller = new AbortController();
    const timeout = window.setTimeout(() => controller.abort(), 5000);
    api.getDeploymentMode(controller.signal)
      .then((response) => { if (active) setMode(readDeploymentMode(response?.mode)); })
      .catch(() => { if (active) setMode('unknown'); })
      .finally(() => window.clearTimeout(timeout));
    return () => {
      active = false;
      window.clearTimeout(timeout);
      controller.abort();
    };
  }, []);

  return <DeploymentModeContext.Provider value={mode}>{children}</DeploymentModeContext.Provider>;
}

export function useDeploymentMode() {
  return useContext(DeploymentModeContext);
}

export function DeploymentModeBadge() {
  const mode = useDeploymentMode();
  return <StatusBadge tone={mode === 'managed' ? 'info' : 'neutral'} dot={false}>{modeCopy[mode].badge}</StatusBadge>;
}

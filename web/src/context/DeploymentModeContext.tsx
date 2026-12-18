import { createContext, useCallback, useContext, useEffect, useState, type ReactNode } from 'react';
import { AsyncSection } from '../components/Feedback';
import { api } from '../api';
import { modeCopy, readDeploymentMode, type DeploymentMode } from '../deploymentMode';
import { StatusBadge } from '../components/Page';

const DeploymentModeContext = createContext({ mode: 'unknown' as DeploymentMode, retry: () => {} });

export function DeploymentModeProvider({ children }: { children: ReactNode }) {
  const [mode, setMode] = useState<DeploymentMode>('loading');
  const [attempt, setAttempt] = useState(0);
  const retry = useCallback(() => {
    setMode('loading');
    setAttempt((value) => value + 1);
  }, []);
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
  }, [attempt]);

  return <DeploymentModeContext.Provider value={{ mode, retry }}>{children}</DeploymentModeContext.Provider>;
}

export function useDeploymentMode() {
  return useContext(DeploymentModeContext).mode;
}

export function DeploymentModeSection({ children }: { children: ReactNode }) {
  const { mode, retry } = useContext(DeploymentModeContext);
  return (
    <AsyncSection
      loading={mode === 'loading'}
      error={mode === 'unknown' ? '無法確認部署模式，請重試。' : ''}
      isEmpty={false}
      empty={null}
      onRetry={retry}
      skeletonRows={1}
    >
      {children}
    </AsyncSection>
  );
}

export function DeploymentModeBadge() {
  const mode = useDeploymentMode();
  return <StatusBadge tone={mode === 'managed' ? 'info' : 'neutral'} dot={false}>{modeCopy[mode].badge}</StatusBadge>;
}

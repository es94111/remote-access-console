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
      error={mode === 'unknown' ? '無法確認部署模式。若重試仍失敗，請管理員檢查 API 部署設定。' : ''}
      isEmpty={false}
      empty={null}
      onRetry={retry}
      skeletonRows={1}
    >
      {children}
    </AsyncSection>
  );
}

export function DeploymentModeBadge({ allowRetry = false }: { allowRetry?: boolean }) {
  const { mode, retry } = useContext(DeploymentModeContext);
  if (mode === 'unknown' && allowRetry) {
    return (
      <button type="button" className="btn btn--sm" onClick={retry} title="若重試仍失敗，請管理員檢查 API 部署設定。">
        模式未確認・重試
      </button>
    );
  }
  return <StatusBadge tone={mode === 'managed' ? 'info' : 'neutral'} dot={false}>{modeCopy[mode].badge}</StatusBadge>;
}

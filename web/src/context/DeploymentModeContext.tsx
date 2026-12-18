import { createContext, useCallback, useContext, useEffect, useId, useState, type ReactNode } from 'react';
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

export function DeploymentModeNotice() {
  const { mode, retry } = useContext(DeploymentModeContext);
  const [hasRetried, setHasRetried] = useState(false);
  const statusId = useId();
  const loading = mode === 'loading';
  const showNotice = mode === 'unknown' || hasRetried;
  const message = mode === 'unknown' ? '無法確認部署模式。可重新確認；若仍失敗，請管理員檢查 API 部署設定。'
    : loading ? '正在重新確認部署模式…' : `部署模式已確認：${modeCopy[mode].badge}。`;

  return (
    <div className={showNotice ? `alert alert--${mode === 'unknown' ? 'warning' : 'info'} mode-notice` : 'sr-only'}>
      <span id={statusId} role="status" aria-atomic="true">{showNotice ? message : ''}</span>
      {showNotice && (
        <button type="button" className="btn mode-notice__retry" aria-describedby={statusId}
          aria-disabled={loading} onClick={() => {
            if (loading) return;
            setHasRetried(true);
            retry();
          }}>
          重新確認部署模式
        </button>
      )}
    </div>
  );
}

export function DeploymentModeBadge() {
  const mode = useDeploymentMode();
  return <StatusBadge tone={mode === 'managed' ? 'info' : 'neutral'} dot={false}>{modeCopy[mode].badge}</StatusBadge>;
}

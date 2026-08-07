import { useCallback, useEffect, useState } from 'react';
import { api, AuditLog } from '../api';
import Icon from '../components/Icon';
import { AsyncSection, EmptyState } from '../components/Feedback';
import { Card, PageHeader } from '../components/Page';

type Kind = 'conn' | 'file' | 'alarm' | 'console';

const KINDS: Array<{ key: Kind; label: string; empty: string }> = [
  { key: 'conn', label: '連線', empty: '尚無使用者連線紀錄。' },
  { key: 'file', label: '檔案傳輸', empty: '尚無檔案傳輸紀錄。' },
  { key: 'alarm', label: '警示', empty: '目前沒有觸發任何警示，這是正常狀態。' },
  { key: 'console', label: '主控台操作', empty: '尚無主控台操作紀錄。' },
];

export default function Audits() {
  const [kind, setKind] = useState<Kind>('conn');
  const [logs, setLogs] = useState<AuditLog[]>([]);
  const [error, setError] = useState('');
  const [loading, setLoading] = useState(true);

  const load = useCallback(async (k: Kind) => {
    setLoading(true);
    setError('');
    try {
      const resp = await api.listAudits(k);
      setLogs(resp.logs);
    } catch (err) {
      setError(err instanceof Error ? err.message : '無法取得審計日誌');
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => { load(kind); }, [kind, load]);

  const active = KINDS.find((k) => k.key === kind)!;

  return (
    <>
      <PageHeader
        title="審計日誌"
        description="依事件類型檢視伺服器紀錄。保留天數可在「設定」中調整。"
        actions={
          <button type="button" className="btn" onClick={() => load(kind)} disabled={loading}>
            <Icon name="refresh" size={16} />重新整理
          </button>
        }
      />

      <div className="tabs" role="tablist" aria-label="日誌類型" style={{ marginBottom: 'var(--space-4)' }}>
        {KINDS.map((k) => (
          <button
            key={k.key}
            type="button"
            role="tab"
            className="tab"
            aria-selected={kind === k.key}
            onClick={() => setKind(k.key)}
          >
            {k.label}
          </button>
        ))}
      </div>

      <Card flush>
        <AsyncSection
          loading={loading}
          error={error}
          isEmpty={logs.length === 0}
          onRetry={() => load(kind)}
          empty={<EmptyState icon="logs" title={`沒有${active.label}紀錄`} description={active.empty} />}
        >
          <div className="table-wrap">
            <table className="table">
              <caption className="sr-only">{active.label}類型的審計日誌</caption>
              <thead>
                <tr>
                  <th scope="col">時間</th>
                  <th scope="col">使用者</th>
                  <th scope="col">設備</th>
                  <th scope="col">動作</th>
                  <th scope="col">內容</th>
                </tr>
              </thead>
              <tbody>
                {logs.map((l) => (
                  <tr key={l.id}>
                    <td className="table__time">{new Date(l.created_at).toLocaleString('zh-TW')}</td>
                    <td className="table__num">{l.user_id ?? '—'}</td>
                    <td className="table__id">{l.device_id ?? '—'}</td>
                    <td>{l.action}</td>
                    <td className="table__truncate text-muted" title={l.detail ?? undefined}>
                      {l.detail ?? '—'}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </AsyncSection>
      </Card>
    </>
  );
}

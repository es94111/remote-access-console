import { useCallback, useEffect, useState } from 'react';
import { api, DashboardStats } from '../api';
import { auditText, translateKind } from '../auditText';
import Icon, { type IconName } from '../components/Icon';
import { AsyncSection, EmptyState, ErrorState } from '../components/Feedback';
import { Card, PageHeader, StatusBadge } from '../components/Page';
import { formatDateTime, useTimezone } from '../timezone';

type StatTone = 'default' | 'accent' | 'success';

export default function Dashboard() {
  const [stats, setStats] = useState<DashboardStats | null>(null);
  const [error, setError] = useState('');
  const [loading, setLoading] = useState(true);
  const timezone = useTimezone();

  const load = useCallback(async () => {
    setLoading(true);
    setError('');
    try {
      setStats(await api.dashboardStats());
    } catch (err) {
      setError(err instanceof Error ? err.message : '無法取得統計資料，請確認伺服器狀態');
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => { load(); }, [load]);

  const cards: Array<{ label: string; value: number; icon: IconName; tone: StatTone; meta?: string }> = stats
    ? [
        { label: '使用者', value: stats.users, icon: 'users', tone: 'accent' },
        { label: '設備總數', value: stats.devices, icon: 'monitor', tone: 'default' },
        {
          label: '線上設備',
          value: stats.online_devices,
          icon: 'activity',
          tone: 'success',
          meta: stats.devices > 0
            ? `占全部設備 ${Math.round((stats.online_devices / stats.devices) * 100)}%`
            : undefined,
        },
        { label: '通訊錄', value: stats.address_books, icon: 'book', tone: 'default' },
        { label: '審計日誌', value: stats.audit_logs, icon: 'logs', tone: 'default' },
      ]
    : [];

  return (
    <>
      <PageHeader
        title="系統總覽"
        description="伺服器目前的使用者、設備與稽核紀錄概況。"
        actions={
          <button type="button" className="btn" onClick={load} disabled={loading}>
            <Icon name="refresh" size={16} />重新整理
          </button>
        }
      />

      {loading && (
        <div className="stat-grid" style={{ marginBottom: 'var(--space-5)' }} aria-busy="true">
          <span className="sr-only" role="status">載入統計資料中…</span>
          {Array.from({ length: 5 }, (_, i) => (
            <div className="stat" key={i}>
              <span className="skeleton skeleton--text" style={{ width: '55%' }} />
              <span className="skeleton" style={{ width: '40%', height: 28 }} />
            </div>
          ))}
        </div>
      )}

      {!loading && error && (
        <div className="card" style={{ marginBottom: 'var(--space-5)' }}>
          <ErrorState message={error} onRetry={load} />
        </div>
      )}

      {!loading && !error && stats && (
        <div className="stat-grid" style={{ marginBottom: 'var(--space-5)' }}>
          {cards.map((c) => (
            <article className="stat" key={c.label}>
              <div className="stat__head">
                <span className={`stat__icon${c.tone === 'default' ? '' : ` stat__icon--${c.tone}`}`}>
                  <Icon name={c.icon} size={16} />
                </span>
                {c.label}
              </div>
              <p className="stat__value">{c.value.toLocaleString('zh-TW')}</p>
              {c.meta && <p className="stat__meta">{c.meta}</p>}
            </article>
          ))}
        </div>
      )}

      <Card title="近期活動" description="最新的稽核事件，完整紀錄請前往審計日誌。" flush>
        <AsyncSection
          loading={loading}
          error={error}
          isEmpty={!stats || stats.recent_audits.length === 0}
          onRetry={load}
          skeletonRows={4}
          empty={
            <EmptyState
              icon="activity"
              title="尚無活動紀錄"
              description="使用者連線、檔案傳輸或主控台操作發生後，事件會顯示在這裡。"
            />
          }
        >
          <div className="table-wrap">
            <table className="table">
              <caption className="sr-only">近期稽核事件列表</caption>
              <thead>
                <tr><th scope="col">時間</th><th scope="col">類型</th><th scope="col">動作</th><th scope="col">詳情</th></tr>
              </thead>
              <tbody>
                {stats?.recent_audits.map((a) => {
                  const text = auditText(a.kind, a.action, a.detail);
                  return (
                    <tr key={a.id}>
                      <td className="table__time">{formatDateTime(a.created_at, timezone)}</td>
                      <td><StatusBadge tone="info" dot={false}>{translateKind(a.kind)}</StatusBadge></td>
                      <td>{text.action}</td>
                      <td className="table__truncate text-muted" title={text.detail}>
                        {text.detail}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        </AsyncSection>
      </Card>
    </>
  );
}

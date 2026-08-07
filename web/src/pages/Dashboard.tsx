import { useCallback, useEffect, useState } from 'react';
import { api, DashboardStats } from '../api';

export default function Dashboard() {
  const [stats, setStats] = useState<DashboardStats | null>(null);
  const [error, setError] = useState('');

  const load = useCallback(async () => {
    try {
      setStats(await api.dashboardStats());
    } catch (err) {
      setError(err instanceof Error ? err.message : '載入失敗');
    }
  }, []);

  useEffect(() => { load(); }, [load]);

  if (!stats) return <div>{error && <div className="status error">{error}</div>}載入中…</div>;

  const cards = [
    { label: '使用者', value: stats.users },
    { label: '設備', value: stats.devices },
    { label: '線上設備', value: stats.online_devices },
    { label: '通訊錄', value: stats.address_books },
    { label: '審計日誌', value: stats.audit_logs },
  ];

  return (
    <div>
      <h2>系統總覽</h2>
      {error && <div className="status error">{error}</div>}
      <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit, minmax(140px, 1fr))', gap: 12, marginBottom: 20 }}>
        {cards.map((c) => (
          <div key={c.label} className="card" style={{ textAlign: 'center' }}>
            <div style={{ fontSize: 28, fontWeight: 700 }}>{c.value}</div>
            <div style={{ color: '#888' }}>{c.label}</div>
          </div>
        ))}
      </div>
      <h3>近期活動</h3>
      <div className="card">
        {stats.recent_audits.length === 0 ? (
          <p>尚無活動記錄。</p>
        ) : (
          <table>
            <thead>
              <tr><th>類型</th><th>動作</th><th>詳情</th></tr>
            </thead>
            <tbody>
              {stats.recent_audits.map((a) => (
                <tr key={a.id}>
                  <td><span className="badge ok">{a.kind}</span></td>
                  <td>{a.action}</td>
                  <td style={{ maxWidth: 400, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{a.detail || '-'}</td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>
    </div>
  );
}

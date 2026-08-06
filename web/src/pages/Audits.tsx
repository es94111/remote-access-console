import { useCallback, useEffect, useState } from 'react';
import { api, AuditLog } from '../api';

type Kind = 'conn' | 'file' | 'alarm' | 'console';
const KINDS: Kind[] = ['conn', 'file', 'alarm', 'console'];

export default function Audits() {
  const [kind, setKind] = useState<Kind>('conn');
  const [logs, setLogs] = useState<AuditLog[]>([]);
  const [error, setError] = useState('');

  const load = useCallback(async (k: Kind) => {
    try {
      const resp = await api.listAudits(k);
      setLogs(resp.logs);
    } catch (err) {
      setError(err instanceof Error ? err.message : '載入失敗');
    }
  }, []);

  useEffect(() => { load(kind); }, [kind, load]);

  return (
    <div>
      <h2>審計日誌</h2>
      <div style={{ marginBottom: 12 }}>
        {KINDS.map((k) => (
          <button
            key={k}
            className={`btn ${kind === k ? 'primary' : ''}`}
            onClick={() => setKind(k)}
          >
            {k}
          </button>
        ))}
      </div>
      {error && <div className="status error">{error}</div>}
      <div className="card">
        <table>
          <thead>
            <tr><th>時間</th><th>使用者</th><th>設備</th><th>動作</th><th>內容</th></tr>
          </thead>
          <tbody>
            {logs.map((l) => (
              <tr key={l.id}>
                <td>{new Date(l.created_at).toLocaleString()}</td>
                <td>{l.user_id ?? '-'}</td>
                <td>{l.device_id ?? '-'}</td>
                <td>{l.action}</td>
                <td style={{ maxWidth: 400, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                  {l.detail ?? '-'}
                </td>
              </tr>
            ))}
            {logs.length === 0 && (
              <tr><td colSpan={5} style={{ textAlign: 'center', color: '#9ca3af' }}>暫無日誌</td></tr>
            )}
          </tbody>
        </table>
      </div>
    </div>
  );
}

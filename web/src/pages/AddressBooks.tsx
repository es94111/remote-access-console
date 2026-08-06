import { useCallback, useEffect, useState } from 'react';
import { api } from '../api';

interface AbProfile {
  guid: string;
  name: string;
  owner_user_id: number | null;
  is_shared: boolean;
}

export default function AddressBooks() {
  const [profiles, setProfiles] = useState<AbProfile[]>([]);
  const [error, setError] = useState('');

  const load = useCallback(async () => {
    try {
      setProfiles(await api.listAbProfiles());
    } catch (err) {
      setError(err instanceof Error ? err.message : '載入失敗');
    }
  }, []);

  useEffect(() => { load(); }, [load]);

  return (
    <div>
      <h2>通訊錄</h2>
      {error && <div className="status error">{error}</div>}
      <div className="card">
        <table>
          <thead>
            <tr><th>名稱</th><th>GUID</th><th>擁有者</th><th>型態</th></tr>
          </thead>
          <tbody>
            {profiles.map((p) => (
              <tr key={p.guid}>
                <td>{p.name}</td>
                <td style={{ fontSize: 12 }}>{p.guid}</td>
                <td>{p.owner_user_id ?? '-'}</td>
                <td>{p.is_shared ? '共享' : '個人'}</td>
              </tr>
            ))}
            {profiles.length === 0 && (
              <tr><td colSpan={4} style={{ textAlign: 'center', color: '#9ca3af' }}>暫無通訊錄</td></tr>
            )}
          </tbody>
        </table>
      </div>
    </div>
  );
}

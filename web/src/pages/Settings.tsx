import { useCallback, useEffect, useState } from 'react';
import { api } from '../api';

export default function Settings() {
  const [days, setDays] = useState<number>(90);
  const [error, setError] = useState('');
  const [saved, setSaved] = useState(false);

  const load = useCallback(async () => {
    try {
      const resp = await api.getAuditRetention();
      setDays(resp.audit_retention_days);
    } catch (err) {
      setError(err instanceof Error ? err.message : '載入失敗');
    }
  }, []);

  useEffect(() => { load(); }, [load]);

  async function save(e: React.FormEvent) {
    e.preventDefault();
    setError('');
    setSaved(false);
    try {
      const resp = await api.setAuditRetention(days);
      setDays(resp.audit_retention_days);
      setSaved(true);
    } catch (err) {
      setError(err instanceof Error ? err.message : '儲存失敗');
    }
  }

  return (
    <div>
      <h2>設定</h2>
      {error && <div className="status error">{error}</div>}
      {saved && <div className="status ok">已儲存</div>}
      <form className="card" onSubmit={save} style={{ maxWidth: 480 }}>
        <h3>審計日誌輪替</h3>
        <p style={{ fontSize: 12, color: '#666', marginBottom: 12 }}>
          超過指定天數的審計日誌會被背景任務自動刪除，避免資料庫無限成長。
        </p>
        <div>
          <label>保留天數</label>
          <input
            type="number"
            min={1}
            max={3650}
            value={days}
            onChange={(e) => setDays(Number(e.target.value))}
          />
        </div>
        <button className="btn primary" style={{ marginTop: 12 }}>儲存</button>
      </form>
    </div>
  );
}

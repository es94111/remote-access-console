import { useCallback, useEffect, useState } from 'react';
import { api, AuditLog } from '../api';
import { auditText } from '../auditText';
import Icon from '../components/Icon';
import { Alert, AsyncSection, EmptyState } from '../components/Feedback';
import { Card, PageHeader } from '../components/Page';
import { formatDateTime, useTimezone } from '../timezone';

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
  const [actionError, setActionError] = useState('');
  const [loading, setLoading] = useState(true);
  const [exporting, setExporting] = useState(false);
  const [editingId, setEditingId] = useState<number | null>(null);
  const [note, setNote] = useState('');
  const [savingNote, setSavingNote] = useState(false);
  const timezone = useTimezone();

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

  async function exportCsv() {
    setActionError('');
    setExporting(true);
    try {
      const blob = await api.exportAuditsCsv(kind);
      const url = URL.createObjectURL(blob);
      const anchor = document.createElement('a');
      anchor.href = url;
      anchor.download = `audits_${kind}.csv`;
      anchor.click();
      URL.revokeObjectURL(url);
    } catch (err) {
      setActionError(err instanceof Error ? err.message : '匯出 CSV 失敗');
    } finally {
      setExporting(false);
    }
  }

  function editNote(log: AuditLog) {
    setEditingId(log.id);
    setNote(log.note || '');
  }

  async function saveNote(id: number) {
    setActionError('');
    setSavingNote(true);
    try {
      const saved = await api.setAuditNote(id, note);
      setLogs((items) => items.map((item) => (item.id === id ? { ...item, note: saved.note } : item)));
      setEditingId(null);
    } catch (err) {
      setActionError(err instanceof Error ? err.message : '儲存備註失敗');
    } finally {
      setSavingNote(false);
    }
  }

  const active = KINDS.find((k) => k.key === kind)!;

  return (
    <>
      <PageHeader
        title="審計日誌"
        description="依事件類型檢視伺服器紀錄。保留天數可在「設定」中調整。"
        actions={
          <span className="btn-group">
            <button type="button" className="btn" onClick={exportCsv} disabled={loading || exporting}>
              <Icon name="download" size={16} />{exporting ? '匯出中…' : '匯出 CSV'}
            </button>
            <button type="button" className="btn" onClick={() => load(kind)} disabled={loading}>
              <Icon name="refresh" size={16} />重新整理
            </button>
          </span>
        }
      />

      {actionError && <Alert tone="error">{actionError}</Alert>}

      <div className="tabs" role="tablist" aria-label="日誌類型" style={{ marginBottom: 'var(--space-4)' }}>
        {KINDS.map((k) => (
          <button key={k.key} type="button" role="tab" className="tab" aria-selected={kind === k.key} onClick={() => setKind(k.key)}>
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
                  <th scope="col">時間</th><th scope="col">使用者</th><th scope="col">設備</th><th scope="col">動作</th><th scope="col">內容</th>
                  {kind === 'conn' && <th scope="col">備註</th>}
                </tr>
              </thead>
              <tbody>
                {logs.map((log) => {
                  const text = auditText(log.kind, log.action, log.detail);
                  return (
                  <tr key={log.id}>
                    <td className="table__time">{formatDateTime(log.created_at, timezone)}</td>
                    <td className="table__num">{log.user_id ?? '—'}</td>
                    <td className="table__id">{log.device_id ?? '—'}</td>
                    <td>{text.action}</td>
                    <td className="table__truncate text-muted" title={text.detail}>{text.detail}</td>
                    {kind === 'conn' && (
                      <td>
                        {editingId === log.id ? (
                          <span className="row" style={{ flexWrap: 'nowrap', minWidth: 260 }}>
                            <input className="input input--sm" value={note} onChange={(e) => setNote(e.target.value)} aria-label="連線備註" autoFocus />
                            <button type="button" className="btn btn--sm btn--primary" onClick={() => saveNote(log.id)} disabled={savingNote}>儲存</button>
                            <button type="button" className="btn btn--sm" onClick={() => setEditingId(null)} disabled={savingNote}>取消</button>
                          </span>
                        ) : (
                          <button type="button" className="btn btn--sm" onClick={() => editNote(log)} title={log.note || '新增備註'}>
                            {log.note || '新增備註'}
                          </button>
                        )}
                      </td>
                    )}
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

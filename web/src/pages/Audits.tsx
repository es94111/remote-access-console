import { useCallback, useEffect, useState } from 'react';
import { api, type AuditFilters, type AuditLog } from '../api';
import { auditText } from '../auditText';
import Icon from '../components/Icon';
import { Alert, AsyncSection, EmptyState } from '../components/Feedback';
import { Card, PageHeader } from '../components/Page';
import { Field, SelectField } from '../components/Form';
import { formatDateTime, useTimezone } from '../timezone';

type Kind = 'conn' | 'file' | 'alarm' | 'console';

const KINDS: Array<{ key: Kind; label: string; empty: string }> = [
  { key: 'conn', label: '連線', empty: '尚無使用者連線紀錄。' },
  { key: 'file', label: '檔案傳輸', empty: '尚無檔案傳輸紀錄。' },
  { key: 'alarm', label: '警示', empty: '目前沒有觸發任何警示，這是正常狀態。' },
  { key: 'console', label: '主控台操作', empty: '尚無主控台操作紀錄。' },
];
const PRIMARY_AUTH = ['', '受控端確認', '一次性密碼', '永久密碼', '交換控制端'];
const SESSION_STATUS: Record<string, string> = { pending: '等待驗證', authorized: '已驗證', ended: '已結束', disconnected: '已中斷' };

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
  const [draft, setDraft] = useState<AuditFilters>({});
  const [filters, setFilters] = useState<AuditFilters>({});
  const timezone = useTimezone();

  const load = useCallback(async (k: Kind) => {
    setLoading(true);
    setError('');
    try {
      const resp = await api.listAudits(k, k === 'conn' ? filters : {});
      setLogs(resp.logs);
    } catch (err) {
      setError(err instanceof Error ? err.message : '無法取得審計日誌');
    } finally {
      setLoading(false);
    }
  }, [filters]);

  useEffect(() => { load(kind); }, [kind, load]);

  async function exportCsv() {
    setActionError('');
    setExporting(true);
    try {
      const blob = await api.exportAuditsCsv(kind, 1000, 0, kind === 'conn' ? filters : {});
      const url = URL.createObjectURL(blob);
      const anchor = document.createElement('a');
      anchor.href = url;
      anchor.download = `audits_${kind}.csv`;
      anchor.click();
      window.setTimeout(() => URL.revokeObjectURL(url), 1000);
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

      {kind === 'conn' && <Card>
        <form className="stack" onSubmit={(event) => { event.preventDefault(); setFilters({ ...draft }); }}>
          <div className="row">
            <Field label="設備 ID" value={draft.device ?? ''} onChange={(event) => setDraft({ ...draft, device: event.target.value })} />
            <Field label="操作者" value={draft.operator ?? ''} onChange={(event) => setDraft({ ...draft, operator: event.target.value })} />
            <Field label="來源 IP" value={draft.source_ip ?? ''} onChange={(event) => setDraft({ ...draft, source_ip: event.target.value })} />
            <SelectField label="驗證方式" value={draft.primary_auth ?? ''} onChange={(event) => setDraft({ ...draft, primary_auth: event.target.value })}>
              {PRIMARY_AUTH.map((label, index) => <option key={label} value={index || ''}>{label || '全部'}</option>)}
            </SelectField>
            <SelectField label="連線狀態" value={draft.connection_state ?? ''} onChange={(event) => setDraft({ ...draft, connection_state: event.target.value })}>
              <option value="">全部</option>
              {Object.entries(SESSION_STATUS).map(([key, label]) => <option key={key} value={key}>{label}</option>)}
            </SelectField>
          </div>
          <div className="btn-group">
            <button type="submit" className="btn">套用篩選</button>
            <button type="button" className="btn" onClick={() => { setDraft({}); setFilters({}); }}>清除篩選</button>
          </div>
        </form>
      </Card>}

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
                  {kind === 'conn' && <th scope="col">連線資訊</th>}
                  {kind === 'conn' && <th scope="col">備註</th>}
                </tr>
              </thead>
              <tbody>
                {logs.map((log) => {
                  const text = auditText(log.kind, log.action, log.detail);
                  return (
                  <tr key={log.id}>
                    <td className="table__time">{formatDateTime(log.created_at, timezone)}</td>
                    <td>{(kind === 'conn' ? log.controller_name : log.user_name) ?? '—'}</td>
                    <td>{log.device_name ?? log.target_device ?? '—'}</td>
                    <td>{text.action}</td>
                    <td className="table__truncate text-muted" title={text.detail}>{text.detail}</td>
                    {kind === 'conn' && <td>
                      {[log.source_device, log.source_ip, PRIMARY_AUTH[log.primary_auth ?? 0], log.two_factor === 1 ? 'TOTP' : log.two_factor === 2 ? '信任設備' : '', SESSION_STATUS[log.connection_state ?? '']].filter(Boolean).join(' · ') || '—'}
                    </td>}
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

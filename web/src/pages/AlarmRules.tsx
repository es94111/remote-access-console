import { useCallback, useEffect, useState } from 'react';
import { api, AlarmRule } from '../api';
import Icon from '../components/Icon';
import Modal from '../components/Modal';
import { Alert, AsyncSection, EmptyState } from '../components/Feedback';
import { CheckField, Field, SubmitButton } from '../components/Form';
import { Card, PageHeader, StatusBadge } from '../components/Page';

const EMPTY_FORM = {
  name: '',
  enabled: true,
  kinds: '*',
  min_severity: '' as string,
  webhook_url: '',
  email_to: '',
};

export default function AlarmRules() {
  const [rules, setRules] = useState<AlarmRule[]>([]);
  const [error, setError] = useState('');
  const [actionError, setActionError] = useState('');
  const [loading, setLoading] = useState(true);
  const [showForm, setShowForm] = useState(false);
  const [editingGuid, setEditingGuid] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [form, setForm] = useState({ ...EMPTY_FORM });

  const load = useCallback(async () => {
    setLoading(true);
    setError('');
    try {
      setRules(await api.listAlarmRules());
    } catch (err) {
      setError(err instanceof Error ? err.message : '無法取得告警規則清單');
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => { load(); }, [load]);

  function openCreate() {
    setEditingGuid(null);
    setForm({ ...EMPTY_FORM });
    setShowForm(true);
  }

  function openEdit(r: AlarmRule) {
    setEditingGuid(r.guid);
    setForm({
      name: r.name,
      enabled: r.enabled,
      kinds: r.kinds,
      min_severity: r.min_severity === null ? '' : String(r.min_severity),
      webhook_url: r.webhook_url || '',
      email_to: r.email_to || '',
    });
    setShowForm(true);
  }

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    setActionError('');
    setSaving(true);
    try {
      const body = {
        name: form.name.trim(),
        enabled: form.enabled,
        kinds: form.kinds.trim() || '*',
        min_severity: form.min_severity.trim() === '' ? null : Number(form.min_severity),
        webhook_url: form.webhook_url.trim() || null,
        email_to: form.email_to.trim() || null,
      };
      if (editingGuid) {
        await api.updateAlarmRule(editingGuid, body);
      } else {
        await api.createAlarmRule(body);
      }
      setShowForm(false);
      await load();
    } catch (err) {
      setActionError(err instanceof Error ? err.message : '儲存失敗');
    } finally {
      setSaving(false);
    }
  }

  async function remove(r: AlarmRule) {
    if (!confirm(`確定刪除告警規則「${r.name}」？`)) return;
    setActionError('');
    try {
      await api.deleteAlarmRule(r.guid);
      await load();
    } catch (err) {
      setActionError(err instanceof Error ? err.message : '刪除失敗');
    }
  }

  async function test(r: AlarmRule) {
    setActionError('');
    try {
      const resp = await api.testAlarmRule(r.guid);
      const parts: string[] = [];
      if (resp.sent_email) parts.push('Email 已寄出');
      if (resp.sent_webhook) parts.push('Webhook 已送出');
      setActionError(`測試通知：${parts.join('、') || '未發送'}`);
    } catch (err) {
      setActionError(err instanceof Error ? err.message : '測試失敗');
    }
  }

  return (
    <>
      <PageHeader
        title="告警規則"
        description="設備觸發 alarm 審計事件時，依規則寄 Email 或 POST webhook。同一設備同一類型 5 分鐘內只通知一次。"
        actions={
          <button type="button" className="btn" onClick={openCreate} disabled={loading}>
            <Icon name="plus" size={16} />新增規則
          </button>
        }
      />

      {actionError && <Alert tone="info">{actionError}</Alert>}

      <Card title="告警規則清單" flush>
        <AsyncSection
          loading={loading}
          error={error}
          isEmpty={rules.length === 0}
          onRetry={load}
          empty={
            <EmptyState
              icon="alert"
              title="尚未建立告警規則"
              description="建立規則後，設備觸發警報事件時會自動寄信或呼叫 webhook。"
            />
          }
        >
          <div className="table-wrap">
            <table className="table">
              <caption className="sr-only">告警規則清單</caption>
              <thead>
                <tr>
                  <th scope="col">名稱</th>
                  <th scope="col">啟用</th>
                  <th scope="col">警報類型</th>
                  <th scope="col">最低嚴重度</th>
                  <th scope="col">通知方式</th>
                  <th scope="col" className="table__actions">操作</th>
                </tr>
              </thead>
              <tbody>
                {rules.map((r) => (
                  <tr key={r.guid}>
                    <td>{r.name}</td>
                    <td>
                      <StatusBadge tone={r.enabled ? 'success' : 'warning'}>{r.enabled ? '啟用' : '停用'}</StatusBadge>
                    </td>
                    <td className="table__truncate" style={{ maxWidth: 200 }}>{r.kinds}</td>
                    <td>{r.min_severity === null ? '不限' : r.min_severity}</td>
                    <td className="table__truncate" style={{ maxWidth: 220 }}>
                      {[r.email_to ? `Email：${r.email_to}` : '', r.webhook_url ? 'Webhook' : ''].filter(Boolean).join('、') || '—'}
                    </td>
                    <td className="table__actions">
                      <span className="btn-group">
                        <button type="button" className="btn btn--sm" onClick={() => test(r)}><Icon name="send" size={14} />測試</button>
                        <button type="button" className="btn btn--sm" onClick={() => openEdit(r)}><Icon name="settings" size={14} />編輯</button>
                        <button type="button" className="btn btn--sm btn--danger" onClick={() => remove(r)}><Icon name="trash" size={14} />刪除</button>
                      </span>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </AsyncSection>
      </Card>

      {showForm && (
        <Modal
          title={editingGuid ? '編輯告警規則' : '新增告警規則'}
          onClose={() => setShowForm(false)}
        >
          {actionError && <Alert tone="error">{actionError}</Alert>}
          <form onSubmit={submit} className="stack">
            <Field label="名稱" value={form.name} onChange={(e) => setForm({ ...form, name: e.target.value })} required />
            <CheckField label="啟用" checked={form.enabled} onChange={(e) => setForm({ ...form, enabled: e.target.checked })} />
            <Field label="警報類型" value={form.kinds} onChange={(e) => setForm({ ...form, kinds: e.target.value })} placeholder="*" hint="* 代表全部；或逗號分隔，如 alarm_0,alarm_1（對應審計動作 alarm_<typ>）。" mono />
            <Field label="最低嚴重度" type="number" value={form.min_severity} onChange={(e) => setForm({ ...form, min_severity: e.target.value })} hint="對應 alarm 事件的 typ 數字下限；留空表示不限。" />
            <Field label="Webhook URL" value={form.webhook_url} onChange={(e) => setForm({ ...form, webhook_url: e.target.value })} placeholder="https://example.com/webhook" mono />
            <Field label="Email 收件人" type="email" value={form.email_to} onChange={(e) => setForm({ ...form, email_to: e.target.value })} placeholder="admin@example.com" hint="可只填其中一種；皆填則同時通知。" />
            <div className="form-actions">
              <SubmitButton loading={saving} loadingText="儲存中…">{editingGuid ? '更新' : '建立'}</SubmitButton>
              <button type="button" className="btn" onClick={() => setShowForm(false)}>取消</button>
            </div>
          </form>
        </Modal>
      )}
    </>
  );
}
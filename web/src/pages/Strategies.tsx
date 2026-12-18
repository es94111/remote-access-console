import { useCallback, useEffect, useState } from 'react';
import { api, Strategy } from '../api';
import Icon from '../components/Icon';
import Modal from '../components/Modal';
import { Alert, AsyncSection, EmptyState } from '../components/Feedback';
import { Field, SubmitButton, CheckField } from '../components/Form';
import { Card, PageHeader, StatusBadge } from '../components/Page';
import { useDeploymentMode } from '../context/DeploymentModeContext';
import { modeCopy } from '../deploymentMode';

export default function Strategies() {
  const mode = useDeploymentMode();
  const [strategies, setStrategies] = useState<Strategy[]>([]);
  const [error, setError] = useState('');
  const [actionError, setActionError] = useState('');
  const [loading, setLoading] = useState(true);
  const [showForm, setShowForm] = useState(false);
  const [editing, setEditing] = useState<Strategy | null>(null);
  const [saving, setSaving] = useState(false);
  const [name, setName] = useState('');
  const [enabled, setEnabled] = useState(true);
  const [settings, setSettings] = useState('{}');

  const load = useCallback(async () => {
    setLoading(true);
    setError('');
    try {
      setStrategies(await api.listStrategies());
    } catch (err) {
      setError(err instanceof Error ? err.message : '無法取得策略清單');
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => { load(); }, [load]);

  function openCreate() {
    setEditing(null);
    setName('');
    setEnabled(true);
    setSettings('{}');
    setShowForm(true);
    setActionError('');
  }

  function openEdit(s: Strategy) {
    setEditing(s);
    setName(s.name);
    setEnabled(s.enabled);
    setSettings(s.settings || '{}');
    setShowForm(true);
    setActionError('');
  }

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    if (!name.trim()) return;
    setActionError('');
    setSaving(true);
    try {
      if (editing) {
        await api.updateStrategy(editing.guid, { name: name.trim(), enabled, settings });
      } else {
        await api.createStrategy({ name: name.trim(), enabled, settings });
      }
      setShowForm(false);
      await load();
    } catch (err) {
      setActionError(err instanceof Error ? err.message : '儲存策略失敗');
    } finally {
      setSaving(false);
    }
  }

  async function remove(s: Strategy) {
    if (!confirm(`確定刪除策略「${s.name}」？此策略及其指派將移除，其他策略不受影響。`)) return;
    setActionError('');
    try {
      await api.deleteStrategy(s.guid);
      await load();
    } catch (err) {
      setActionError(err instanceof Error ? err.message : '刪除策略失敗');
    }
  }

  async function duplicate(s: Strategy) {
    setActionError('');
    try {
      await api.duplicateStrategy(s.guid);
      await load();
    } catch (err) {
      setActionError(err instanceof Error ? err.message : '複製策略失敗');
    }
  }

  return (
    <>
      <PageHeader
        title="策略"
        description={modeCopy[mode].strategies}
        actions={
          <button type="button" className="btn btn--primary" onClick={openCreate}>
            <Icon name="plus" size={16} />新增策略
          </button>
        }
      />

      {actionError && <Alert tone="error">{actionError}</Alert>}

      <Card flush>
        <AsyncSection
          loading={loading}
          error={error}
          isEmpty={strategies.length === 0}
          onRetry={load}
          empty={
            <EmptyState
              icon="layers"
              title="尚未建立任何策略"
              description="建立策略後，可指派給使用者、設備或設備群組。"
              action={
                <button type="button" className="btn btn--primary" onClick={openCreate}>
                  <Icon name="plus" size={16} />新增策略
                </button>
              }
            />
          }
        >
          <div className="table-wrap">
            <table className="table">
              <caption className="sr-only">策略列表</caption>
              <thead>
                <tr>
                  <th scope="col">名稱</th>
                  <th scope="col">狀態</th>
                  <th scope="col">設定</th>
                  <th scope="col" className="table__actions">操作</th>
                </tr>
              </thead>
              <tbody>
                {strategies.map((s) => (
                  <tr key={s.guid}>
                    <td>{s.name}</td>
                    <td>
                      <StatusBadge tone={s.enabled ? 'success' : 'warning'}>
                        {s.enabled ? '啟用' : '停用'}
                      </StatusBadge>
                    </td>
                    <td className="table__truncate text-muted" title={s.settings}>{s.settings}</td>
                    <td className="table__actions">
                      <button type="button" className="btn btn--sm" onClick={() => openEdit(s)}>
                        <Icon name="settings" size={14} />編輯
                      </button>
                      <button type="button" className="btn btn--sm" onClick={() => duplicate(s)}>
                        <Icon name="copy" size={14} />複製
                      </button>
                      <button type="button" className="btn btn--sm btn--danger" onClick={() => remove(s)}>
                        <Icon name="trash" size={14} />刪除
                      </button>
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
          title={editing ? '編輯策略' : '新增策略'}
          description="以 JSON 鍵值描述用戶端設定（如 allow-clipboard: true）。"
          onClose={() => setShowForm(false)}
          footer={
            <>
              <button type="button" className="btn" onClick={() => setShowForm(false)}>取消</button>
              <SubmitButton loading={saving} form="strategy-form" loadingText="儲存中…">
                {editing ? '儲存' : '建立策略'}
              </SubmitButton>
            </>
          }
        >
          <form id="strategy-form" className="stack" onSubmit={submit}>
            <Field label="名稱" value={name} onChange={(e) => setName(e.target.value)} required />
            <CheckField
              label="啟用"
              checked={enabled}
              onChange={(e) => setEnabled(e.target.checked)}
              hint={mode === 'managed' ? '若此策略排在第一順位，受控端下次同步時會撤回仍由此策略控制的設定，不會改套下一順位。' : '此開關變更的是策略的啟用狀態。'}
            />
            <Field
              label="設定（JSON）"
              value={settings}
              onChange={(e) => setSettings(e.target.value)}
              hint='例如 {"allow-clipboard": true, "enable-audio": false}'
              mono
            />
            <p className="text-muted" style={{ fontSize: 'var(--text-xs)' }}>
              {modeCopy[mode].strategies}
            </p>
          </form>
        </Modal>
      )}
    </>
  );
}
import { useCallback, useEffect, useState } from 'react';
import { api, ControlRole } from '../api';
import Icon from '../components/Icon';
import Modal from '../components/Modal';
import { Alert, AsyncSection, EmptyState } from '../components/Feedback';
import { CheckField, Field, SubmitButton } from '../components/Form';
import { Card, PageHeader, StatusBadge } from '../components/Page';
import { useDeploymentMode } from '../context/DeploymentModeContext';
import { modeCopy } from '../deploymentMode';

interface Catalog {
  perms: Array<{ key: string; label: string }>;
  states: Array<{ key: string; label: string }>;
}

/** 解析 perms JSON 字串為 Map<permKey, stateKey> */
function parsePerms(perms: string): Record<string, string> {
  try {
    const obj = JSON.parse(perms || '{}');
    return typeof obj === 'object' && obj ? obj as Record<string, string> : {};
  } catch {
    return {};
  }
}

export default function ControlRoles() {
  const mode = useDeploymentMode();
  const [roles, setRoles] = useState<ControlRole[]>([]);
  const [catalog, setCatalog] = useState<Catalog>({ perms: [], states: [] });
  const [error, setError] = useState('');
  const [actionError, setActionError] = useState('');
  const [loading, setLoading] = useState(true);
  const [showForm, setShowForm] = useState(false);
  const [editing, setEditing] = useState<ControlRole | null>(null);
  const [saving, setSaving] = useState(false);
  const [name, setName] = useState('');
  const [enabled, setEnabled] = useState(true);
  const [permsMap, setPermsMap] = useState<Record<string, string>>({});

  const load = useCallback(async () => {
    setLoading(true);
    setError('');
    try {
      const [rs, cat] = await Promise.all([api.listControlRoles(), api.controlRoleCatalog()]);
      setRoles(rs);
      setCatalog(cat);
    } catch (err) {
      setError(err instanceof Error ? err.message : '無法取得控制角色清單');
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => { load(); }, [load]);

  function openCreate() {
    setEditing(null);
    setName('');
    setEnabled(true);
    setPermsMap({});
    setShowForm(true);
    setActionError('');
  }

  function openEdit(r: ControlRole) {
    setEditing(r);
    setName(r.name);
    setEnabled(r.enabled);
    setPermsMap(parsePerms(r.perms));
    setShowForm(true);
    setActionError('');
  }

  function setState(permKey: string, stateKey: string) {
    setPermsMap((prev) => ({ ...prev, [permKey]: stateKey }));
  }

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    if (!name.trim()) return;
    setActionError('');
    setSaving(true);
    // 補齊未設定的權限為 default
    const full: Record<string, string> = {};
    for (const p of catalog.perms) {
      full[p.key] = permsMap[p.key] || 'default';
    }
    const perms = JSON.stringify(full);
    try {
      if (editing) {
        await api.updateControlRole(editing.guid, { name: name.trim(), perms, enabled });
      } else {
        await api.createControlRole({ name: name.trim(), perms, enabled });
      }
      setShowForm(false);
      await load();
    } catch (err) {
      setActionError(err instanceof Error ? err.message : '儲存控制角色失敗');
    } finally {
      setSaving(false);
    }
  }

  async function remove(r: ControlRole) {
    if (!confirm(`確定刪除控制角色「${r.name}」？`)) return;
    setActionError('');
    try {
      await api.deleteControlRole(r.guid);
      await load();
    } catch (err) {
      setActionError(err instanceof Error ? err.message : '刪除控制角色失敗');
    }
  }

  return (
    <>
      <PageHeader
        title="控制角色"
        description={modeCopy[mode].controlRoles}
        actions={
          <button type="button" className="btn btn--primary" onClick={openCreate}>
            <Icon name="plus" size={16} />新增控制角色
          </button>
        }
      />

      {actionError && <Alert tone="error">{actionError}</Alert>}

      <Card flush>
        <AsyncSection
          loading={loading}
          error={error}
          isEmpty={roles.length === 0}
          onRetry={load}
          empty={
            <EmptyState
              icon="shield"
              title="沒有控制角色"
              description="建立控制角色，在「使用者」頁指派給使用者。"
              action={
                <button type="button" className="btn btn--primary" onClick={openCreate}>
                  <Icon name="plus" size={16} />新增控制角色
                </button>
              }
            />
          }
        >
          <div className="table-wrap">
            <table className="table">
              <caption className="sr-only">控制角色列表</caption>
              <thead>
                <tr>
                  <th scope="col">名稱</th>
                  <th scope="col">權限設定</th>
                  <th scope="col" className="table__actions">操作</th>
                </tr>
              </thead>
              <tbody>
                {roles.map((r) => {
                  const p = parsePerms(r.perms);
                  const set = Object.values(p).filter((v) => v && v !== 'default').length;
                  return (
                    <tr key={r.guid}>
                      <td>
                        {r.name}
                        {['Default', 'Not Logged'].includes(r.name) && (
                          <span className="badge" style={{ marginLeft: 'var(--space-2)' }}>內建</span>
                        )}
                      </td>
                      <td>
                        {!r.enabled ? <StatusBadge tone="neutral">停用</StatusBadge> : set === 0 ? (
                          <span className="text-muted">全部使用用戶端設定</span>
                        ) : (
                          <StatusBadge tone="info" dot={false}>{set} 項覆蓋</StatusBadge>
                        )}
                      </td>
                      <td className="table__actions">
                        <button type="button" className="btn btn--sm" onClick={() => openEdit(r)}>
                          <Icon name="settings" size={14} />編輯
                        </button>
                        {!['Default', 'Not Logged'].includes(r.name) && (
                          <button type="button" className="btn btn--sm btn--danger" onClick={() => remove(r)}>
                            <Icon name="trash" size={14} />刪除
                          </button>
                        )}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        </AsyncSection>
      </Card>

      {showForm && (
        <Modal
          title={editing ? '編輯控制角色' : '新增控制角色'}
          description="每個權限可設為「使用用戶端設定」、「啟用」或「停用」。"
          size="lg"
          onClose={() => setShowForm(false)}
          footer={
            <>
              <button type="button" className="btn" onClick={() => setShowForm(false)}>取消</button>
              <SubmitButton loading={saving} form="cr-form" loadingText="儲存中…">
                {editing ? '儲存' : '建立控制角色'}
              </SubmitButton>
            </>
          }
        >
          <form id="cr-form" className="stack" onSubmit={submit}>
            <Field label="名稱" value={name} readOnly={!!editing && ['Default', 'Not Logged'].includes(editing.name)} onChange={(e) => setName(e.target.value)} required />
            <CheckField label="啟用控制角色" checked={enabled} onChange={(event) => setEnabled(event.target.checked)} />
            <div className="cr-grid">
              <div className="cr-grid__head">
                <span>權限</span>
                {catalog.states.map((s) => (
                  <span key={s.key} className="cr-grid__state">{s.label}</span>
                ))}
              </div>
              {catalog.perms.map((p) => (
                <div key={p.key} className="cr-grid__row">
                  <span className="cr-grid__label">{p.label}</span>
                  {catalog.states.map((s) => (
                    <label key={s.key} className="cr-grid__radio">
                      <input
                        type="radio"
                        name={`perm-${p.key}`}
                        checked={(permsMap[p.key] || 'default') === s.key}
                        onChange={() => setState(p.key, s.key)}
                      />
                    </label>
                  ))}
                </div>
              ))}
            </div>
            <p className="text-muted" style={{ fontSize: 'var(--text-xs)' }}>
              {modeCopy[mode].controlRoles}
            </p>
          </form>
        </Modal>
      )}
    </>
  );
}
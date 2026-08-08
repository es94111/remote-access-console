import { useCallback, useEffect, useState } from 'react';
import { api, AdminRole, PermCatalog } from '../api';
import Icon from '../components/Icon';
import Modal from '../components/Modal';
import PermissionGrid from '../components/PermissionGrid';
import { Alert, AsyncSection, EmptyState } from '../components/Feedback';
import { Field, SubmitButton } from '../components/Form';
import { Card, PageHeader, StatusBadge } from '../components/Page';

export default function Roles() {
  const [roles, setRoles] = useState<AdminRole[]>([]);
  const [catalog, setCatalog] = useState<PermCatalog>({ groups: [] });
  const [error, setError] = useState('');
  const [actionError, setActionError] = useState('');
  const [loading, setLoading] = useState(true);
  // 編輯/新增對話框共用狀態。editing 為 null 代表新增模式。
  const [editing, setEditing] = useState<AdminRole | null>(null);
  const [showForm, setShowForm] = useState(false);
  const [saving, setSaving] = useState(false);
  const [name, setName] = useState('');
  const [selected, setSelected] = useState<Set<string>>(new Set());

  const load = useCallback(async () => {
    setLoading(true);
    setError('');
    try {
      const [rs, cat] = await Promise.all([api.listRoles(), api.listPermCatalog()]);
      setRoles(rs);
      setCatalog(cat);
    } catch (err) {
      setError(err instanceof Error ? err.message : '無法取得角色清單');
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => { load(); }, [load]);

  function openCreate() {
    setEditing(null);
    setName('');
    setSelected(new Set());
    setShowForm(true);
    setActionError('');
  }

  function openEdit(r: AdminRole) {
    setEditing(r);
    setName(r.name);
    setSelected(new Set((r.perms || '').split(',').map((p) => p.trim()).filter(Boolean)));
    setShowForm(true);
    setActionError('');
  }

  function toggle(key: string) {
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  }

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    if (!name.trim()) return;
    setActionError('');
    setSaving(true);
    const perms = Array.from(selected).join(',');
    try {
      if (editing) {
        await api.updateRole(editing.guid, { name: name.trim(), perms });
      } else {
        await api.createRole({ name: name.trim(), perms });
      }
      setShowForm(false);
      await load();
    } catch (err) {
      setActionError(err instanceof Error ? err.message : '儲存角色失敗，請確認名稱未重複');
    } finally {
      setSaving(false);
    }
  }

  async function remove(r: AdminRole) {
    if (!confirm(`確定刪除角色「${r.name}」？已指派此角色的使用者將失去對應權限。`)) return;
    setActionError('');
    try {
      await api.deleteRole(r.guid);
      await load();
    } catch (err) {
      setActionError(err instanceof Error ? err.message : '刪除角色失敗');
    }
  }

  return (
    <>
      <PageHeader
        title="管理角色"
        description="把部分主控台權限委派給非管理員。勾選要授予的權限，指派給使用者後即可生效。"
        actions={
          <button type="button" className="btn btn--primary" onClick={openCreate}>
            <Icon name="plus" size={16} />新增角色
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
              title="尚未建立任何角色"
              description="建立角色後，可在「使用者」頁面把角色指派給特定成員，讓他們存取部分管理功能。"
              action={
                <button type="button" className="btn btn--primary" onClick={openCreate}>
                  <Icon name="plus" size={16} />新增角色
                </button>
              }
            />
          }
        >
          <div className="table-wrap">
            <table className="table">
              <caption className="sr-only">管理角色列表</caption>
              <thead>
                <tr>
                  <th scope="col">名稱</th>
                  <th scope="col">權限</th>
                  <th scope="col" className="table__actions">操作</th>
                </tr>
              </thead>
              <tbody>
                {roles.map((r) => {
                  const keys = (r.perms || '').split(',').map((p) => p.trim()).filter(Boolean);
                  return (
                    <tr key={r.guid}>
                      <td>{r.name}</td>
                      <td>
                        {keys.length === 0 ? (
                          <span className="text-muted">未設定權限</span>
                        ) : (
                          <span className="tag-list">
                            {keys.map((k) => (
                              <StatusBadge key={k} tone="info" dot={false}>{k}</StatusBadge>
                            ))}
                          </span>
                        )}
                      </td>
                      <td className="table__actions">
                        <button type="button" className="btn btn--sm" onClick={() => openEdit(r)}>
                          <Icon name="settings" size={14} />編輯
                        </button>
                        <button type="button" className="btn btn--sm btn--danger" onClick={() => remove(r)}>
                          <Icon name="trash" size={14} />刪除
                        </button>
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
          title={editing ? '編輯管理角色' : '新增管理角色'}
          description="勾選要授予的權限。角色決定成員能看到哪些主控台頁面與操作。"
          size="lg"
          onClose={() => setShowForm(false)}
          footer={
            <>
              <button type="button" className="btn" onClick={() => setShowForm(false)}>取消</button>
              <SubmitButton loading={saving} form="role-form" loadingText="儲存中…">
                {editing ? '儲存' : '建立角色'}
              </SubmitButton>
            </>
          }
        >
          <form id="role-form" className="stack" onSubmit={submit}>
            <Field
              label="名稱"
              value={name}
              onChange={(e) => setName(e.target.value)}
              required
            />
            <PermissionGrid
              catalog={catalog}
              selected={selected}
              onToggle={toggle}
            />
          </form>
        </Modal>
      )}
    </>
  );
}
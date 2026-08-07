import { useCallback, useEffect, useState } from 'react';
import { api, AdminRole } from '../api';
import Icon from '../components/Icon';
import Modal from '../components/Modal';
import { Alert, AsyncSection, EmptyState } from '../components/Feedback';
import { Field, SubmitButton } from '../components/Form';
import { Card, PageHeader, StatusBadge } from '../components/Page';

export default function Roles() {
  const [roles, setRoles] = useState<AdminRole[]>([]);
  const [error, setError] = useState('');
  const [actionError, setActionError] = useState('');
  const [loading, setLoading] = useState(true);
  const [showForm, setShowForm] = useState(false);
  const [saving, setSaving] = useState(false);
  const [name, setName] = useState('');
  const [perms, setPerms] = useState('');

  const load = useCallback(async () => {
    setLoading(true);
    setError('');
    try {
      setRoles(await api.listRoles());
    } catch (err) {
      setError(err instanceof Error ? err.message : '無法取得角色清單');
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => { load(); }, [load]);

  async function createRole(e: React.FormEvent) {
    e.preventDefault();
    setActionError('');
    setSaving(true);
    try {
      await api.createRole({ name, perms });
      setShowForm(false);
      setName(''); setPerms('');
      await load();
    } catch (err) {
      setActionError(err instanceof Error ? err.message : '建立角色失敗，請確認名稱未重複');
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
        description="把部分主控台權限委派給非管理員。權限鍵以逗號分隔，例如 users:list,devices:list。"
        actions={
          <button type="button" className="btn btn--primary" onClick={() => setShowForm(true)}>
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
                <button type="button" className="btn btn--primary" onClick={() => setShowForm(true)}>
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
          title="新增管理角色"
          description="角色決定成員能看到哪些主控台頁面與操作。"
          onClose={() => setShowForm(false)}
          footer={
            <>
              <button type="button" className="btn" onClick={() => setShowForm(false)}>取消</button>
              <SubmitButton loading={saving} form="role-form" loadingText="建立中…">建立角色</SubmitButton>
            </>
          }
        >
          <form id="role-form" className="stack" onSubmit={createRole}>
            <Field label="名稱" value={name} onChange={(e) => setName(e.target.value)} required />
            <Field
              label="權限"
              value={perms}
              onChange={(e) => setPerms(e.target.value)}
              placeholder="users:list,devices:list"
              hint="以逗號分隔權限鍵，留空代表此角色暫無任何權限。"
              mono
            />
          </form>
        </Modal>
      )}
    </>
  );
}

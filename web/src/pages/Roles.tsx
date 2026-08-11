import { useCallback, useEffect, useState } from 'react';
import { api, AdminRole, DeviceGroup, PermCatalog, UserGroup } from '../api';
import Icon from '../components/Icon';
import Modal from '../components/Modal';
import PermissionGrid from '../components/PermissionGrid';
import { Alert, AsyncSection, EmptyState } from '../components/Feedback';
import { CheckField, Field, SelectField, SubmitButton } from '../components/Form';
import { Card, PageHeader, StatusBadge } from '../components/Page';

const ROLE_TYPES = [
  { value: 'global', label: '全域（Global）', hint: '可管理所有資源' },
  { value: 'individual', label: '個人（Individual）', hint: '只能管理自己的設備與日誌' },
  { value: 'group_scoped', label: '群組範圍（Group Scoped）', hint: '只能管理所選群組內的使用者與設備' },
] as const;

const ROLE_TYPE_LABEL: Record<string, string> = {
  global: '全域',
  individual: '個人',
  group_scoped: '群組範圍',
};

export default function Roles() {
  const [roles, setRoles] = useState<AdminRole[]>([]);
  const [catalog, setCatalog] = useState<PermCatalog>({ groups: [] });
  const [userGroups, setUserGroups] = useState<UserGroup[]>([]);
  const [deviceGroups, setDeviceGroups] = useState<DeviceGroup[]>([]);
  const [error, setError] = useState('');
  const [actionError, setActionError] = useState('');
  const [loading, setLoading] = useState(true);
  // 編輯/新增對話框共用狀態。editing 為 null 代表新增模式。
  const [editing, setEditing] = useState<AdminRole | null>(null);
  const [showForm, setShowForm] = useState(false);
  const [saving, setSaving] = useState(false);
  const [name, setName] = useState('');
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [roleType, setRoleType] = useState<'global' | 'individual' | 'group_scoped'>('global');
  const [ugSelected, setUgSelected] = useState<Set<string>>(new Set());
  const [dgSelected, setDgSelected] = useState<Set<string>>(new Set());
  const [includeUnassigned, setIncludeUnassigned] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    setError('');
    try {
      const [rs, cat, ugs, dgs] = await Promise.all([
        api.listRoles(),
        api.listPermCatalog(),
        api.listUserGroups(),
        api.listDeviceGroups(),
      ]);
      setRoles(rs);
      setCatalog(cat);
      setUserGroups(ugs);
      setDeviceGroups(dgs);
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
    setRoleType('global');
    setUgSelected(new Set());
    setDgSelected(new Set());
    setIncludeUnassigned(false);
    setShowForm(true);
    setActionError('');
  }

  function openEdit(r: AdminRole) {
    setEditing(r);
    setName(r.name);
    setSelected(new Set((r.perms || '').split(',').map((p) => p.trim()).filter(Boolean)));
    setRoleType(r.role_type || 'global');
    setUgSelected(new Set(r.scope?.user_group_guids || []));
    setDgSelected(new Set(r.scope?.device_group_guids || []));
    setIncludeUnassigned(r.scope?.include_unassigned || false);
    setShowForm(true);
    setActionError('');
  }

  function toggle(setter: React.Dispatch<React.SetStateAction<Set<string>>>, key: string) {
    setter((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  }

  function togglePerm(key: string) {
    toggle(setSelected, key);
  }

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    if (!name.trim()) return;
    setActionError('');
    setSaving(true);
    const perms = Array.from(selected).join(',');
    const scope =
      roleType === 'group_scoped'
        ? {
            user_group_guids: Array.from(ugSelected),
            device_group_guids: Array.from(dgSelected),
            include_unassigned: includeUnassigned,
          }
        : undefined;
    const body = { name: name.trim(), perms, role_type: roleType, scope };
    try {
      if (editing) {
        await api.updateRole(editing.guid, body);
      } else {
        await api.createRole(body);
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
        description="把部分主控台權限委派給非管理員。選擇角色類型與權限，指派給使用者後即可生效。"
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
                  <th scope="col">類型</th>
                  <th scope="col">權限</th>
                  <th scope="col" className="table__actions">操作</th>
                </tr>
              </thead>
              <tbody>
                {roles.map((r) => {
                  const keys = (r.perms || '').split(',').map((p) => p.trim()).filter(Boolean);
                  const scopeSummary =
                    r.role_type === 'group_scoped' && r.scope
                      ? `群組: ${r.scope.user_group_guids.length} 個使用者群組 / ${r.scope.device_group_guids.length} 個設備群組${r.scope.include_unassigned ? ' +未指派' : ''}`
                      : undefined;
                  return (
                    <tr key={r.guid}>
                      <td>{r.name}</td>
                      <td>
                        <StatusBadge tone={r.role_type === 'global' ? 'success' : r.role_type === 'group_scoped' ? 'warning' : 'info'} dot={false}>
                          {ROLE_TYPE_LABEL[r.role_type] || r.role_type}
                        </StatusBadge>
                        {scopeSummary && <div className="text-muted text-sm">{scopeSummary}</div>}
                      </td>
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
          description="選擇角色類型與權限。角色決定成員能看到哪些主控台頁面與操作。"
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
            <SelectField
              label="角色類型"
              value={roleType}
              onChange={(e) => setRoleType(e.target.value as typeof roleType)}
              hint={ROLE_TYPES.find((t) => t.value === roleType)?.hint}
            >
              {ROLE_TYPES.map((t) => (
                <option key={t.value} value={t.value}>{t.label}</option>
              ))}
            </SelectField>
            {roleType === 'group_scoped' && (
              <div className="stack">
                <div className="field">
                  <span className="field__label">可管理的使用者群組</span>
                  {userGroups.length === 0 ? (
                    <p className="field__hint">尚無使用者群組</p>
                  ) : (
                    <div className="stack">
                      {userGroups.map((g) => (
                        <CheckField
                          key={g.guid}
                          label={g.name}
                          checked={ugSelected.has(g.guid)}
                          onChange={() => toggle(setUgSelected, g.guid)}
                        />
                      ))}
                    </div>
                  )}
                </div>
                <div className="field">
                  <span className="field__label">可管理的設備群組</span>
                  {deviceGroups.length === 0 ? (
                    <p className="field__hint">尚無設備群組</p>
                  ) : (
                    <div className="stack">
                      {deviceGroups.map((g) => (
                        <CheckField
                          key={g.guid}
                          label={g.name}
                          checked={dgSelected.has(g.guid)}
                          onChange={() => toggle(setDgSelected, g.guid)}
                        />
                      ))}
                    </div>
                  )}
                </div>
                <CheckField
                  label="包含未指派設備"
                  hint="裝置清單中的 unassigned 設備也可管理"
                  checked={includeUnassigned}
                  onChange={(e) => setIncludeUnassigned(e.target.checked)}
                />
              </div>
            )}
            <PermissionGrid
              catalog={catalog}
              selected={selected}
              onToggle={togglePerm}
            />
          </form>
        </Modal>
      )}
    </>
  );
}

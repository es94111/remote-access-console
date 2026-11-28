import { useCallback, useEffect, useState } from 'react';
import { api, AdminRole, ControlRole, Device, User, UserGroup } from '../api';
import Icon from '../components/Icon';
import Modal from '../components/Modal';
import ActionMenu, { type MenuAction } from '../components/ActionMenu';
import { Alert, AsyncSection, EmptyState } from '../components/Feedback';
import { CheckField, Field, SelectField, SubmitButton } from '../components/Form';
import { Card, PageHeader, StatusBadge } from '../components/Page';
import { BackupCodesDialog, TfaDialog, WhitelistDialog } from '../components/UserDialogs';

export default function Users() {
  const [users, setUsers] = useState<User[]>([]);
  const [userGroups, setUserGroups] = useState<UserGroup[]>([]);
  const [roles, setRoles] = useState<AdminRole[]>([]);
  const [controlRoles, setControlRoles] = useState<ControlRole[]>([]);
  // 每位使用者的控制角色 guid（userGuid → controlRoleGuid）
  const [userControlRoles, setUserControlRoles] = useState<Record<string, string>>({});
  // 每位使用者的管理角色 guid 清單（userGuid → role guids，多角色聯集）
  const [userRoles, setUserRoles] = useState<Record<string, string[]>>({});
  const [error, setError] = useState('');
  const [actionError, setActionError] = useState('');
  const [loading, setLoading] = useState(true);

  const [showForm, setShowForm] = useState(false);
  const [saving, setSaving] = useState(false);
  const [name, setName] = useState('');
  const [password, setPassword] = useState('');
  const [email, setEmail] = useState('');
  const [displayName, setDisplayName] = useState('');

  const [tfaUser, setTfaUser] = useState<User | null>(null);
  const [tfaData, setTfaData] = useState<{ secret: string; otpauth_uri: string } | null>(null);
  const [backupUser, setBackupUser] = useState<User | null>(null);
  const [backupCodes, setBackupCodes] = useState<string[]>([]);
  const [whitelistUser, setWhitelistUser] = useState<User | null>(null);
  // 批次指派設備給使用者
  const [assignUser, setAssignUser] = useState<User | null>(null);
  const [devicesForAssign, setDevicesForAssign] = useState<Device[]>([]);
  const [assignSelected, setAssignSelected] = useState<Set<string>>(new Set());

  const load = useCallback(async () => {
    setLoading(true);
    setError('');
    try {
      const [resp, groups, roleList, crList] = await Promise.all([
        api.listUsers(), api.listUserGroups(), api.listRoles(), api.listControlRoles(),
      ]);
      setUsers(resp.users);
      setUserGroups(groups);
      setRoles(roleList);
      setControlRoles(crList);
      // 取每位使用者的控制角色（非管理員才有意義）
      const crMap: Record<string, string> = {};
      // 取每位使用者的管理角色（多角色）
      const roleMap: Record<string, string[]> = {};
      await Promise.all(
        resp.users
          .filter((u) => !u.is_admin)
          .map(async (u) => {
            try {
              const r = await api.getUserControlRole(u.guid);
              if (r.control_role_guid) crMap[u.guid] = r.control_role_guid;
            } catch { /* ignore */ }
            try {
              const rr = await api.listUserRoles(u.guid);
              roleMap[u.guid] = rr.role_guids || [];
            } catch { /* ignore */ }
          }),
      );
      setUserControlRoles(crMap);
      setUserRoles(roleMap);
    } catch (err) {
      setError(err instanceof Error ? err.message : '無法取得使用者清單');
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => { load(); }, [load]);

  async function run(fn: () => Promise<unknown>, fallback: string) {
    setActionError('');
    try {
      await fn();
      await load();
    } catch (err) {
      setActionError(err instanceof Error ? err.message : fallback);
    }
  }

  async function createUser(e: React.FormEvent) {
    e.preventDefault();
    setActionError('');
    setSaving(true);
    try {
      await api.createUser({ name, password, email, display_name: displayName });
      setShowForm(false);
      setName(''); setPassword(''); setEmail(''); setDisplayName('');
      await load();
    } catch (err) {
      setActionError(err instanceof Error ? err.message : '建立使用者失敗，請確認帳號未重複且密碼符合策略');
    } finally {
      setSaving(false);
    }
  }

  async function openTfa(u: User) {
    setTfaUser(u);
    setTfaData(null);
    try {
      setTfaData(await api.tfaGenerate(u.guid));
    } catch (err) {
      setTfaUser(null);
      setActionError(err instanceof Error ? err.message : '產生 2FA 密鑰失敗');
    }
  }

  async function confirmTfa(code: string) {
    if (!tfaUser) return;
    // 錯誤由 TfaDialog 內部顯示，不在此攔截
    await api.tfaEnable(tfaUser.guid, code);
    setTfaUser(null);
    await load();
  }

  async function openBackupCodes(u: User) {
    if (!confirm(`確定為「${u.name}」產生新的 2FA 備用碼？舊的備用碼會立即失效。`)) return;
    setActionError('');
    try {
      const resp = await api.generateBackupCodes(u.guid);
      setBackupUser(u);
      setBackupCodes(resp.codes);
    } catch (err) {
      setActionError(err instanceof Error ? err.message : '產生備用碼失敗');
    }
  }

  async function saveWhitelist(value: string) {
    if (!whitelistUser) return;
    await run(() => api.setIpWhitelist(whitelistUser.guid, value), '設定 IP 白名單失敗');
    setWhitelistUser(null);
  }

  async function openAssignDevices(u: User) {
    setAssignUser(u);
    setAssignSelected(new Set());
    try {
      const resp = await api.listDevices();
      setDevicesForAssign(resp.devices);
    } catch (err) {
      setActionError(err instanceof Error ? err.message : '無法取得設備清單');
      setAssignUser(null);
    }
  }

  async function saveAssignDevices() {
    if (!assignUser) return;
    await run(() => api.assignDevicesToUser(assignUser.guid, Array.from(assignSelected)), '指派設備失敗');
    setAssignUser(null);
  }

  function rowActions(u: User): MenuAction[] {
    const actions: MenuAction[] = [
      { label: u.status === 0 ? '啟用帳號' : '停用帳號', icon: 'power', onSelect: () =>
          run(() => api.setUserStatus(u.guid, u.status === 0 ? 'enable' : 'disable'), '變更帳號狀態失敗') },
      { label: u.tfa_enabled ? '重新設定 2FA' : '設定 2FA', icon: 'key', onSelect: () => openTfa(u) },
    ];
    if (u.tfa_enabled) {
      actions.push({ label: '產生備用碼', icon: 'copy', onSelect: () => openBackupCodes(u) });
      actions.push({
        label: '停用 2FA',
        icon: 'lock',
        onSelect: () => {
          if (!confirm(`確定停用「${u.name}」的兩步驟驗證？帳號安全性將降低。`)) return;
          run(() => api.tfaDisable(u.guid), '停用 2FA 失敗');
        },
      });
    }
    actions.push({ label: 'IP 白名單', icon: 'shield', onSelect: () => setWhitelistUser(u) });
    actions.push({ label: '指派設備', icon: 'monitor', onSelect: () => openAssignDevices(u) });
    if (!u.tfa_enabled) {
      actions.push({
        label: u.email_2fa_enabled ? '停用 Email 登入驗證' : '啟用 Email 登入驗證',
        icon: 'mail',
        onSelect: () => {
          if (u.email_2fa_enabled) {
            if (!confirm(`確定停用「${u.name}」的 Email 登入驗證？`)) return;
            run(() => api.setEmail2fa(u.guid, false), '變更 Email 登入驗證失敗');
          } else {
            if (!u.email_verified) {
              setActionError('該使用者尚未驗證 Email，無法啟用 Email 登入驗證');
              return;
            }
            if (!confirm(`確定啟用「${u.name}」的 Email 登入驗證？之後登入主控台需輸入 Email 驗證碼。`)) return;
            run(() => api.setEmail2fa(u.guid, true), '變更 Email 登入驗證失敗');
          }
        },
      });
    }
    actions.push({
      label: '強制登出',
      icon: 'logout',
      separated: true,
      onSelect: () => {
        if (!confirm(`確定強制登出「${u.name}」？他將被踢出所有已登入的裝置。`)) return;
        run(() => api.forceLogout(u.guid), '強制登出失敗');
      },
    });
    actions.push({
      label: '刪除使用者',
      icon: 'trash',
      danger: true,
      onSelect: () => {
        if (!confirm(`確定刪除使用者「${u.name}」？此操作無法復原。`)) return;
        run(() => api.deleteUser(u.guid), '刪除使用者失敗');
      },
    });
    return actions;
  }

  return (
    <>
      <PageHeader
        title="使用者管理"
        description="管理帳號狀態、群組歸屬、管理角色與兩步驟驗證。"
        actions={
          <button type="button" className="btn btn--primary" onClick={() => setShowForm(true)}>
            <Icon name="plus" size={16} />新增使用者
          </button>
        }
      />

      {actionError && <Alert tone="error">{actionError}</Alert>}

      <Card flush description={loading ? undefined : `共 ${users.length} 位使用者`}>
        <AsyncSection
          loading={loading}
          error={error}
          isEmpty={users.length === 0}
          onRetry={load}
          empty={
            <EmptyState
              icon="users"
              title="尚無使用者"
              description="直接建立帳號，或到「邀請」頁面產生註冊連結讓成員自行註冊。"
              action={
                <button type="button" className="btn btn--primary" onClick={() => setShowForm(true)}>
                  <Icon name="plus" size={16} />新增使用者
                </button>
              }
            />
          }
        >
          <div className="table-wrap">
            <table className="table">
              <caption className="sr-only">使用者列表</caption>
              <thead>
                <tr>
                  <th scope="col">帳號</th>
                  <th scope="col">顯示名稱</th>
                  <th scope="col">Email</th>
                  <th scope="col">管理角色</th>
                  <th scope="col">控制角色</th>
                  <th scope="col">群組</th>
                  <th scope="col">IP 白名單</th>
                  <th scope="col">狀態</th>
                  <th scope="col">2FA</th>
                  <th scope="col" className="table__actions">操作</th>
                </tr>
              </thead>
              <tbody>
                {users.map((u) => (
                  <tr key={u.guid}>
                    <td>
                      {u.name}
                      {u.is_admin && (
                        <>
                          {' '}
                          <StatusBadge tone="warning" dot={false}>管理員</StatusBadge>
                        </>
                      )}
                    </td>
                    <td>{u.display_name || <span className="text-muted">—</span>}</td>
                    <td>{u.email || <span className="text-muted">—</span>}</td>
                    <td>
                      {u.is_admin ? (
                        <span className="text-muted">管理員</span>
                      ) : (
                        <select
                          multiple
                          size={Math.min(3, roles.length + 1)}
                          className="select select--sm"
                          aria-label={`${u.name} 的管理角色`}
                          value={userRoles[u.guid] || []}
                          onChange={(e) => {
                            const selected = Array.from(e.target.selectedOptions).map((o) => o.value);
                            run(() => api.setUserRoles(u.guid, selected), '指派角色失敗');
                          }}
                        >
                          {roles.map((r) => <option key={r.guid} value={r.guid}>{r.name}</option>)}
                        </select>
                      )}
                    </td>
                    <td>
                      <SelectField
                        label={`${u.name} 的控制角色`}
                        compact
                        value={userControlRoles[u.guid] ?? ''}
                        disabled={u.is_admin}
                        onChange={(e) => run(() => api.assignUserControlRole(u.guid, e.target.value), '指派控制角色失敗')}
                      >
                        <option value="">Default</option>
                        {controlRoles.filter((r) => r.name !== 'Not Logged').map((r) => <option key={r.guid} value={r.guid}>{r.name}</option>)}
                      </SelectField>
                    </td>
                    <td>
                      <SelectField
                        label={`${u.name} 的使用者群組`}
                        compact
                        value={u.group_name ?? ''}
                        onChange={(e) => {
                          const g = userGroups.find((x) => x.name === e.target.value);
                          run(() => api.assignUserGroup(u.guid, g ? g.guid : ''), '指派群組失敗');
                        }}
                      >
                        <option value="">未分組</option>
                        {userGroups.map((g) => <option key={g.guid} value={g.name}>{g.name}</option>)}
                      </SelectField>
                    </td>
                    <td className="table__id table__truncate" title={u.ip_whitelist || undefined}>
                      {u.ip_whitelist || '不限制'}
                    </td>
                    <td>
                      <StatusBadge tone={u.status === 0 ? 'danger' : 'success'}>
                        {u.status === 0 ? '已停用' : '啟用中'}
                      </StatusBadge>
                    </td>
                    <td>
                      <StatusBadge tone={u.tfa_enabled ? (u.tfa_expired ? 'warning' : 'success') : 'neutral'}>
                        {u.tfa_enabled ? (u.tfa_expired ? '已過期' : '已啟用') : '未啟用'}
                      </StatusBadge>
                    </td>
                    <td className="table__actions">
                      <ActionMenu actions={rowActions(u)} label={`${u.name} 的操作選單`} />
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
          title="新增使用者"
          description="建立後可再指派群組與管理角色。"
          size="lg"
          onClose={() => setShowForm(false)}
          footer={
            <>
              <button type="button" className="btn" onClick={() => setShowForm(false)}>取消</button>
              <SubmitButton loading={saving} form="user-form" loadingText="建立中…">建立使用者</SubmitButton>
            </>
          }
        >
          <form id="user-form" className="form-grid" onSubmit={createUser}>
            <Field
              label="帳號"
              value={name}
              onChange={(e) => setName(e.target.value)}
              autoComplete="off"
              required
            />
            <Field
              label="密碼"
              type="password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              autoComplete="new-password"
              hint="需符合「設定」頁面中的登入策略。"
              required
            />
            <Field
              label="Email"
              type="email"
              inputMode="email"
              value={email}
              onChange={(e) => setEmail(e.target.value)}
              placeholder="name@example.com"
              hint="選填，用於 Email 登入驗證碼。"
            />
            <Field
              label="顯示名稱"
              value={displayName}
              onChange={(e) => setDisplayName(e.target.value)}
              hint="選填，顯示於用戶端與主控台。"
            />
          </form>
        </Modal>
      )}

      {tfaUser && (
        <TfaDialog user={tfaUser} data={tfaData} onConfirm={confirmTfa} onClose={() => setTfaUser(null)} />
      )}
      {backupUser && (
        <BackupCodesDialog user={backupUser} codes={backupCodes} onClose={() => setBackupUser(null)} />
      )}
      {whitelistUser && (
        <WhitelistDialog user={whitelistUser} onSave={saveWhitelist} onClose={() => setWhitelistUser(null)} />
      )}

      {assignUser && (
        <Modal
          title={`指派設備給 ${assignUser.name}`}
          description="勾選要指派給此使用者的設備。已指派的設備會改由該使用者擁有。"
          size="lg"
          onClose={() => setAssignUser(null)}
          footer={
            <>
              <button type="button" className="btn" onClick={() => setAssignUser(null)}>取消</button>
              <button type="button" className="btn btn--primary" onClick={saveAssignDevices}>
                指派 {assignSelected.size} 台設備
              </button>
            </>
          }
        >
          {devicesForAssign.length === 0 ? (
            <p className="text-muted">尚無設備可指派。</p>
          ) : (
            <div className="stack">
              {devicesForAssign.map((d) => (
                <CheckField
                  key={d.guid}
                  label={`${d.name || d.guid}（${d.guid}）`}
                  checked={assignSelected.has(d.guid)}
                  onChange={() => {
                    setAssignSelected((prev) => {
                      const next = new Set(prev);
                      if (next.has(d.guid)) next.delete(d.guid);
                      else next.add(d.guid);
                      return next;
                    });
                  }}
                />
              ))}
            </div>
          )}
        </Modal>
      )}
    </>
  );
}

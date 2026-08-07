import { useCallback, useEffect, useState } from 'react';
import { api, AdminRole, User, UserGroup } from '../api';

export default function Users() {
  const [users, setUsers] = useState<User[]>([]);
  const [userGroups, setUserGroups] = useState<UserGroup[]>([]);
  const [roles, setRoles] = useState<AdminRole[]>([]);
  const [error, setError] = useState('');
  const [showForm, setShowForm] = useState(false);
  const [name, setName] = useState('');
  const [password, setPassword] = useState('');
  const [email, setEmail] = useState('');
  const [displayName, setDisplayName] = useState('');
  const [tfaUser, setTfaUser] = useState<User | null>(null);
  const [tfaData, setTfaData] = useState<{ secret: string; otpauth_uri: string } | null>(null);
  const [tfaCode, setTfaCode] = useState('');
  const [backupUser, setBackupUser] = useState<User | null>(null);
  const [backupCodes, setBackupCodes] = useState<string[]>([]);

  const load = useCallback(async () => {
    try {
      const [resp, groups, roleList] = await Promise.all([api.listUsers(), api.listUserGroups(), api.listRoles()]);
      setUsers(resp.users);
      setUserGroups(groups);
      setRoles(roleList);
    } catch (err) {
      setError(err instanceof Error ? err.message : '載入失敗');
    }
  }, []);

  useEffect(() => { load(); }, [load]);

  async function createUser(e: React.FormEvent) {
    e.preventDefault();
    setError('');
    try {
      await api.createUser({ name, password, email, display_name: displayName });
      setShowForm(false);
      setName(''); setPassword(''); setEmail(''); setDisplayName('');
      load();
    } catch (err) {
      setError(err instanceof Error ? err.message : '建立失敗');
    }
  }

  async function toggleStatus(u: User) {
    try {
      await api.setUserStatus(u.guid, u.status === 0 ? 'enable' : 'disable');
      load();
    } catch (err) {
      setError(err instanceof Error ? err.message : '操作失敗');
    }
  }

  async function remove(u: User) {
    if (!confirm(`確定刪除使用者 ${u.name}？`)) return;
    try {
      await api.deleteUser(u.guid);
      load();
    } catch (err) {
      setError(err instanceof Error ? err.message : '刪除失敗');
    }
  }

  async function openTfa(u: User) {
    setTfaUser(u);
    setTfaData(null);
    setTfaCode('');
    try {
      setTfaData(await api.tfaGenerate(u.guid));
    } catch (err) {
      setError(err instanceof Error ? err.message : '產生 2FA 失敗');
    }
  }

  async function confirmTfa() {
    if (!tfaUser || !tfaCode) return;
    try {
      await api.tfaEnable(tfaUser.guid, tfaCode);
      setTfaUser(null);
      load();
    } catch (err) {
      setError(err instanceof Error ? err.message : '啟用 2FA 失敗');
    }
  }

  async function disableTfa(u: User) {
    if (!confirm(`確定停用 ${u.name} 的 2FA？`)) return;
    try {
      await api.tfaDisable(u.guid);
      load();
    } catch (err) {
      setError(err instanceof Error ? err.message : '停用 2FA 失敗');
    }
  }

  async function assignGroup(u: User, groupGuid: string) {
    try {
      await api.assignUserGroup(u.guid, groupGuid);
      load();
    } catch (err) {
      setError(err instanceof Error ? err.message : '指派群組失敗');
    }
  }

  async function assignRole(u: User, roleGuid: string) {
    try {
      await api.assignUserRole(u.guid, roleGuid);
      load();
    } catch (err) {
      setError(err instanceof Error ? err.message : '指派角色失敗');
    }
  }

  async function forceLogout(u: User) {
    if (!confirm(`確定強制登出使用者 ${u.name}？他將被踢出所有裝置。`)) return;
    try {
      await api.forceLogout(u.guid);
      load();
    } catch (err) {
      setError(err instanceof Error ? err.message : '強制登出失敗');
    }
  }

  async function openBackupCodes(u: User) {
    if (!confirm(`確定為 ${u.name} 產生新的 2FA 備用碼？舊的備用碼會被清除。`)) return;
    try {
      const resp = await api.generateBackupCodes(u.guid);
      setBackupUser(u);
      setBackupCodes(resp.codes);
    } catch (err) {
      setError(err instanceof Error ? err.message : '產生備用碼失敗');
    }
  }

  async function setWhitelist(u: User) {
    const input = prompt(
      `設定 ${u.name} 的 IP 白名單（逗號分隔 IP/CIDR，留空清除）：`,
      u.ip_whitelist || ''
    );
    if (input === null) return;
    try {
      await api.setIpWhitelist(u.guid, input.trim());
      load();
    } catch (err) {
      setError(err instanceof Error ? err.message : '設定白名單失敗');
    }
  }

  return (
    <div>
      <h2>使用者管理</h2>
      <div style={{ marginBottom: 12 }}>
        <button className="btn primary" onClick={() => setShowForm(!showForm)}>
          {showForm ? '取消' : '新增使用者'}
        </button>
      </div>

      {showForm && (
        <form className="card" onSubmit={createUser} style={{ marginBottom: 16 }}>
          <h3>新增使用者</h3>
          <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 12 }}>
            <div><label>帳號 *</label><input value={name} onChange={(e) => setName(e.target.value)} required /></div>
            <div><label>密碼 *</label><input type="password" value={password} onChange={(e) => setPassword(e.target.value)} required /></div>
            <div><label>Email</label><input value={email} onChange={(e) => setEmail(e.target.value)} /></div>
            <div><label>顯示名稱</label><input value={displayName} onChange={(e) => setDisplayName(e.target.value)} /></div>
          </div>
          <button className="btn primary" style={{ marginTop: 12 }}>建立</button>
        </form>
      )}

      {error && <div className="status error">{error}</div>}

      <div className="card">
        <table>
          <thead>
            <tr><th>帳號</th><th>顯示名稱</th><th>Email</th><th>管理員</th><th>管理角色</th><th>群組</th><th>IP白名單</th><th>狀態</th><th>2FA</th><th>操作</th></tr>
          </thead>
          <tbody>
            {users.map((u) => (
              <tr key={u.guid}>
                <td>{u.name}</td>
                <td>{u.display_name || '-'}</td>
                <td>{u.email || '-'}</td>
                <td>{u.is_admin ? '管理員' : '一般'}</td>
                <td>
                  <select
                    value={u.role_id ?? ''}
                    onChange={(e) => assignRole(u, e.target.value)}
                    style={{ padding: '4px 6px', border: '1px solid var(--border)', borderRadius: 4, fontSize: 12 }}
                    disabled={u.is_admin}
                  >
                    <option value="">無角色</option>
                    {roles.map((r) => (
                      <option key={r.guid} value={r.guid}>{r.name}</option>
                    ))}
                  </select>
                </td>
                <td>
                  <select
                    value={u.group_name ?? ''}
                    onChange={(e) => {
                      const g = userGroups.find((x) => x.name === e.target.value);
                      assignGroup(u, g ? g.guid : '');
                    }}
                    style={{ padding: '4px 6px', border: '1px solid var(--border)', borderRadius: 4, fontSize: 12 }}
                  >
                    <option value="">未分組</option>
                    {userGroups.map((g) => (
                      <option key={g.guid} value={g.name}>{g.name}</option>
                    ))}
                  </select>
                </td>
                <td style={{ fontSize: 12 }}>{u.ip_whitelist || '-'}</td>
                <td>
                  <span className={`badge ${u.status === 0 ? 'off' : 'ok'}`}>
                    {u.status === 0 ? '停用' : '啟用'}
                  </span>
                </td>
                <td>
                  <span className={`badge ${u.tfa_enabled ? 'ok' : 'off'}`}>
                    {u.tfa_enabled ? '已啟用' : '未啟用'}
                  </span>
                </td>
                <td>
                  <button className="btn sm" onClick={() => openTfa(u)}>2FA</button>
                  {u.tfa_enabled && <button className="btn sm" onClick={() => disableTfa(u)}>停用2FA</button>}
                  {u.tfa_enabled && <button className="btn sm" onClick={() => openBackupCodes(u)}>備用碼</button>}
                  <button className="btn sm" onClick={() => toggleStatus(u)}>
                    {u.status === 0 ? '啟用' : '停用'}
                  </button>
                  <button className="btn sm" onClick={() => forceLogout(u)}>強制登出</button>
                  <button className="btn sm" onClick={() => setWhitelist(u)}>IP白名單</button>
                  <button className="btn sm danger" onClick={() => remove(u)}>刪除</button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>

      {tfaUser && tfaData && (
        <div style={{ position: 'fixed', inset: 0, background: 'rgba(0,0,0,.5)', display: 'flex', alignItems: 'center', justifyContent: 'center', zIndex: 100 }}>
          <div className="card" style={{ maxWidth: 420, width: '100%', padding: 20 }}>
            <h3>設定 2FA — {tfaUser.name}</h3>
            <p style={{ fontSize: 12, color: '#666' }}>
              用 Google Authenticator / Aegis 掃描以下 URI，或手動輸入密鑰：
            </p>
            <div style={{ background: '#111', padding: 10, borderRadius: 6, fontSize: 12, wordBreak: 'break-all', marginBottom: 12 }}>
              {tfaData.otpauth_uri}
            </div>
            <p style={{ fontSize: 12, color: '#666' }}>密鑰：<code>{tfaData.secret}</code></p>
            <div style={{ marginTop: 12 }}>
              <label>輸入 App 顯示的 6 位驗證碼</label>
              <input value={tfaCode} onChange={(e) => setTfaCode(e.target.value)} placeholder="000000" />
            </div>
            <div style={{ marginTop: 12, display: 'flex', gap: 8 }}>
              <button className="btn primary" onClick={confirmTfa} disabled={tfaCode.length !== 6}>啟用</button>
              <button className="btn" onClick={() => setTfaUser(null)}>取消</button>
            </div>
          </div>
        </div>
      )}

      {backupUser && (
        <div style={{ position: 'fixed', inset: 0, background: 'rgba(0,0,0,.5)', display: 'flex', alignItems: 'center', justifyContent: 'center', zIndex: 100 }}>
          <div className="card" style={{ maxWidth: 420, width: '100%', padding: 20 }}>
            <h3>2FA 備用碼 — {backupUser.name}</h3>
            <p style={{ fontSize: 12, color: '#666', marginBottom: 12 }}>
              以下備用碼僅顯示一次，請立即保存。每個備用碼只能用一次，用於無法使用驗證器 App 時登入。
            </p>
            <div style={{ background: '#111', padding: 12, borderRadius: 6, fontFamily: 'monospace', fontSize: 14, lineHeight: 1.8 }}>
              {backupCodes.map((c) => <div key={c}>{c}</div>)}
            </div>
            <div style={{ marginTop: 12, display: 'flex', gap: 8 }}>
              <button className="btn primary" onClick={() => navigator.clipboard.writeText(backupCodes.join('\n'))}>複製</button>
              <button className="btn" onClick={() => setBackupUser(null)}>關閉</button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

import { useCallback, useEffect, useState } from 'react';
import { api, User } from '../api';

export default function Users() {
  const [users, setUsers] = useState<User[]>([]);
  const [error, setError] = useState('');
  const [showForm, setShowForm] = useState(false);
  const [name, setName] = useState('');
  const [password, setPassword] = useState('');
  const [email, setEmail] = useState('');
  const [displayName, setDisplayName] = useState('');

  const load = useCallback(async () => {
    try {
      const resp = await api.listUsers();
      setUsers(resp.users);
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
            <tr><th>帳號</th><th>顯示名稱</th><th>Email</th><th>角色</th><th>狀態</th><th>操作</th></tr>
          </thead>
          <tbody>
            {users.map((u) => (
              <tr key={u.guid}>
                <td>{u.name}</td>
                <td>{u.display_name || '-'}</td>
                <td>{u.email || '-'}</td>
                <td>{u.is_admin ? '管理員' : '一般'}</td>
                <td>
                  <span className={`badge ${u.status === 0 ? 'off' : 'ok'}`}>
                    {u.status === 0 ? '停用' : '啟用'}
                  </span>
                </td>
                <td>
                  <button className="btn sm" onClick={() => toggleStatus(u)}>
                    {u.status === 0 ? '啟用' : '停用'}
                  </button>
                  <button className="btn sm danger" onClick={() => remove(u)}>刪除</button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  );
}

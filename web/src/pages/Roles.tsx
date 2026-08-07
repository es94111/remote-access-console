import { useCallback, useEffect, useState } from 'react';
import { api, AdminRole } from '../api';

export default function Roles() {
  const [roles, setRoles] = useState<AdminRole[]>([]);
  const [error, setError] = useState('');
  const [showForm, setShowForm] = useState(false);
  const [name, setName] = useState('');
  const [perms, setPerms] = useState('');

  const load = useCallback(async () => {
    try {
      setRoles(await api.listRoles());
    } catch (err) {
      setError(err instanceof Error ? err.message : '載入失敗');
    }
  }, []);

  useEffect(() => { load(); }, [load]);

  async function createRole(e: React.FormEvent) {
    e.preventDefault();
    setError('');
    try {
      await api.createRole({ name, perms });
      setShowForm(false);
      setName(''); setPerms('');
      load();
    } catch (err) {
      setError(err instanceof Error ? err.message : '建立失敗');
    }
  }

  async function remove(r: AdminRole) {
    if (!confirm(`確定刪除角色 ${r.name}？`)) return;
    try {
      await api.deleteRole(r.guid);
      load();
    } catch (err) {
      setError(err instanceof Error ? err.message : '刪除失敗');
    }
  }

  return (
    <div>
      <h2>管理角色</h2>
      <p className="card" style={{ marginBottom: 12 }}>
        管理角色可將部分主控台權限委派給非管理員。權限鍵以逗號分隔，例如 <code>users:list,devices:list</code>。
      </p>
      <div style={{ marginBottom: 12 }}>
        <button className="btn primary" onClick={() => setShowForm(!showForm)}>
          {showForm ? '取消' : '新增角色'}
        </button>
      </div>

      {showForm && (
        <form className="card" onSubmit={createRole} style={{ marginBottom: 16 }}>
          <h3>新增角色</h3>
          <div><label>名稱 *</label><input value={name} onChange={(e) => setName(e.target.value)} required /></div>
          <div style={{ marginTop: 8 }}>
            <label>權限（逗號分隔）</label>
            <input value={perms} onChange={(e) => setPerms(e.target.value)} placeholder="users:list,devices:list" />
          </div>
          <button className="btn primary" style={{ marginTop: 12 }}>建立</button>
        </form>
      )}

      {error && <div className="status error">{error}</div>}

      <div className="card">
        <table>
          <thead>
            <tr><th>名稱</th><th>權限</th><th>操作</th></tr>
          </thead>
          <tbody>
            {roles.map((r) => (
              <tr key={r.guid}>
                <td>{r.name}</td>
                <td style={{ fontSize: 12 }}>{r.perms || '-'}</td>
                <td><button className="btn sm danger" onClick={() => remove(r)}>刪除</button></td>
              </tr>
            ))}
            {roles.length === 0 && (
              <tr><td colSpan={3} style={{ textAlign: 'center', color: '#9ca3af' }}>暫無角色</td></tr>
            )}
          </tbody>
        </table>
      </div>
    </div>
  );
}

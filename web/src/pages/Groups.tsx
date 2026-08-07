import { useCallback, useEffect, useState } from 'react';
import { api, DeviceGroup, GroupAccess, UserGroup } from '../api';

export default function Groups() {
  const [userGroups, setUserGroups] = useState<UserGroup[]>([]);
  const [deviceGroups, setDeviceGroups] = useState<DeviceGroup[]>([]);
  const [access, setAccess] = useState<GroupAccess[]>([]);
  const [error, setError] = useState('');

  // 新增表單狀態
  const [showUserGroupForm, setShowUserGroupForm] = useState(false);
  const [ugName, setUgName] = useState('');
  const [ugNote, setUgNote] = useState('');
  const [showDeviceGroupForm, setShowDeviceGroupForm] = useState(false);
  const [dgName, setDgName] = useState('');
  const [dgNote, setDgNote] = useState('');
  // 跨群組存取
  const [fromGroup, setFromGroup] = useState('');
  const [toGroup, setToGroup] = useState('');

  const load = useCallback(async () => {
    try {
      const [ugs, dgs, acc] = await Promise.all([
        api.listUserGroups(),
        api.listDeviceGroups(),
        api.listGroupAccess(),
      ]);
      setUserGroups(ugs);
      setDeviceGroups(dgs);
      setAccess(acc);
    } catch (err) {
      setError(err instanceof Error ? err.message : '載入失敗');
    }
  }, []);

  useEffect(() => { load(); }, [load]);

  async function createUserGroup(e: React.FormEvent) {
    e.preventDefault();
    setError('');
    try {
      await api.createUserGroup({ name: ugName, note: ugNote });
      setShowUserGroupForm(false);
      setUgName(''); setUgNote('');
      load();
    } catch (err) {
      setError(err instanceof Error ? err.message : '建立失敗');
    }
  }

  async function removeUserGroup(g: UserGroup) {
    if (!confirm(`確定刪除使用者群組 ${g.name}？`)) return;
    try {
      await api.deleteUserGroup(g.guid);
      load();
    } catch (err) {
      setError(err instanceof Error ? err.message : '刪除失敗');
    }
  }

  async function createDeviceGroup(e: React.FormEvent) {
    e.preventDefault();
    setError('');
    try {
      await api.createDeviceGroup({ name: dgName, note: dgNote });
      setShowDeviceGroupForm(false);
      setDgName(''); setDgNote('');
      load();
    } catch (err) {
      setError(err instanceof Error ? err.message : '建立失敗');
    }
  }

  async function removeDeviceGroup(g: DeviceGroup) {
    if (!confirm(`確定刪除設備群組 ${g.name}？`)) return;
    try {
      await api.deleteDeviceGroup(g.guid);
      load();
    } catch (err) {
      setError(err instanceof Error ? err.message : '刪除失敗');
    }
  }

  async function addAccess(e: React.FormEvent) {
    e.preventDefault();
    setError('');
    if (!fromGroup || !toGroup) return;
    try {
      await api.addGroupAccess({ from_group_guid: fromGroup, to_group_guid: toGroup });
      setFromGroup(''); setToGroup('');
      load();
    } catch (err) {
      setError(err instanceof Error ? err.message : '新增失敗');
    }
  }

  async function removeAccess(a: GroupAccess) {
    if (!confirm(`確定移除「${a.from_group_name} → ${a.to_group_name}」的存取權限？`)) return;
    try {
      await api.removeGroupAccess({ from_group_guid: a.from_group_guid, to_group_guid: a.to_group_guid });
      load();
    } catch (err) {
      setError(err instanceof Error ? err.message : '移除失敗');
    }
  }

  const selectStyle = { padding: '8px', border: '1px solid var(--border)', borderRadius: 6, fontSize: 14, marginRight: 8 };

  return (
    <div>
      <h2>群組與跨群組存取</h2>
      <p style={{ fontSize: 13, color: 'var(--muted)', marginBottom: 16 }}>
        使用者可歸屬一個使用者群組，設備可歸屬一個設備群組。跨群組存取規則可讓特定群組存取另一群組的使用者設備。
      </p>

      {error && <div className="status error">{error}</div>}

      {/* 使用者群組 */}
      <div className="card" style={{ marginBottom: 16 }}>
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 12 }}>
          <h3>使用者群組</h3>
          <button className="btn primary sm" onClick={() => setShowUserGroupForm(!showUserGroupForm)}>
            {showUserGroupForm ? '取消' : '新增'}
          </button>
        </div>
        {showUserGroupForm && (
          <form onSubmit={createUserGroup} style={{ marginBottom: 12, display: 'flex', gap: 8 }}>
            <input value={ugName} onChange={(e) => setUgName(e.target.value)} placeholder="群組名稱 *" required
              style={{ padding: '8px', border: '1px solid var(--border)', borderRadius: 6 }} />
            <input value={ugNote} onChange={(e) => setUgNote(e.target.value)} placeholder="備註"
              style={{ padding: '8px', border: '1px solid var(--border)', borderRadius: 6 }} />
            <button className="btn primary">建立</button>
          </form>
        )}
        {userGroups.length === 0 ? (
          <p style={{ fontSize: 13, color: 'var(--muted)' }}>尚未建立使用者群組</p>
        ) : (
          <table>
            <thead><tr><th>名稱</th><th>成員數</th><th>備註</th><th>操作</th></tr></thead>
            <tbody>
              {userGroups.map((g) => (
                <tr key={g.guid}>
                  <td>{g.name}</td>
                  <td>{g.member_count}</td>
                  <td>{g.note || '-'}</td>
                  <td><button className="btn sm danger" onClick={() => removeUserGroup(g)}>刪除</button></td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>

      {/* 設備群組 */}
      <div className="card" style={{ marginBottom: 16 }}>
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 12 }}>
          <h3>設備群組</h3>
          <button className="btn primary sm" onClick={() => setShowDeviceGroupForm(!showDeviceGroupForm)}>
            {showDeviceGroupForm ? '取消' : '新增'}
          </button>
        </div>
        {showDeviceGroupForm && (
          <form onSubmit={createDeviceGroup} style={{ marginBottom: 12, display: 'flex', gap: 8 }}>
            <input value={dgName} onChange={(e) => setDgName(e.target.value)} placeholder="群組名稱 *" required
              style={{ padding: '8px', border: '1px solid var(--border)', borderRadius: 6 }} />
            <input value={dgNote} onChange={(e) => setDgNote(e.target.value)} placeholder="備註"
              style={{ padding: '8px', border: '1px solid var(--border)', borderRadius: 6 }} />
            <button className="btn primary">建立</button>
          </form>
        )}
        {deviceGroups.length === 0 ? (
          <p style={{ fontSize: 13, color: 'var(--muted)' }}>尚未建立設備群組</p>
        ) : (
          <table>
            <thead><tr><th>名稱</th><th>設備數</th><th>備註</th><th>操作</th></tr></thead>
            <tbody>
              {deviceGroups.map((g) => (
                <tr key={g.guid}>
                  <td>{g.name}</td>
                  <td>{g.device_count}</td>
                  <td>{g.note || '-'}</td>
                  <td><button className="btn sm danger" onClick={() => removeDeviceGroup(g)}>刪除</button></td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>

      {/* 跨群組存取 */}
      <div className="card">
        <h3>跨群組存取控制</h3>
        <p style={{ fontSize: 12, color: 'var(--muted)', marginBottom: 12 }}>
          允許「來源群組」的使用者存取「目標群組」使用者的設備。
        </p>
        {userGroups.length >= 2 && (
          <form onSubmit={addAccess} style={{ marginBottom: 12, display: 'flex', alignItems: 'center', flexWrap: 'wrap' }}>
            <select value={fromGroup} onChange={(e) => setFromGroup(e.target.value)} style={selectStyle}>
              <option value="">來源群組…</option>
              {userGroups.map((g) => <option key={g.guid} value={g.guid}>{g.name}</option>)}
            </select>
            <span style={{ marginRight: 8 }}>→</span>
            <select value={toGroup} onChange={(e) => setToGroup(e.target.value)} style={selectStyle}>
              <option value="">目標群組…</option>
              {userGroups.map((g) => <option key={g.guid} value={g.guid}>{g.name}</option>)}
            </select>
            <button className="btn primary" disabled={!fromGroup || !toGroup}>新增規則</button>
          </form>
        )}
        {userGroups.length < 2 && (
          <p style={{ fontSize: 13, color: 'var(--muted)', marginBottom: 12 }}>至少需要 2 個使用者群組才能設定跨群組存取。</p>
        )}
        {access.length === 0 ? (
          <p style={{ fontSize: 13, color: 'var(--muted)' }}>尚未設定任何跨群組存取規則</p>
        ) : (
          <table>
            <thead><tr><th>來源群組</th><th>目標群組</th><th>操作</th></tr></thead>
            <tbody>
              {access.map((a) => (
                <tr key={a.id}>
                  <td>{a.from_group_name}</td>
                  <td>{a.to_group_name}</td>
                  <td><button className="btn sm danger" onClick={() => removeAccess(a)}>移除</button></td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>
    </div>
  );
}

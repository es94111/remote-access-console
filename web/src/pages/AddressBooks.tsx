import { useCallback, useEffect, useState } from 'react';
import { api, AbPeer, AbTag } from '../api';

interface AbProfile {
  guid: string;
  name: string;
  owner_user_id: number | null;
  is_shared: boolean;
}

interface AbPermission {
  share_type: string;
  perm: string;
  target_id: number | null;
  target_name: string | null;
}

export default function AddressBooks() {
  const [profiles, setProfiles] = useState<AbProfile[]>([]);
  const [error, setError] = useState('');
  const [permAb, setPermAb] = useState<AbProfile | null>(null);
  const [perms, setPerms] = useState<AbPermission[]>([]);
  const [shareType, setShareType] = useState('user');
  const [target, setTarget] = useState('');
  const [perm, setPerm] = useState('read');
  const [contentAb, setContentAb] = useState<AbProfile | null>(null);
  const [tags, setTags] = useState<AbTag[]>([]);
  const [peers, setPeers] = useState<AbPeer[]>([]);
  const [newTag, setNewTag] = useState('');
  const [newPeer, setNewPeer] = useState<AbPeer>({ peer_id: '', alias: '', username: '', hostname: '', platform: '', tags: [] });

  const load = useCallback(async () => {
    try {
      setProfiles(await api.listAbProfiles());
    } catch (err) {
      setError(err instanceof Error ? err.message : '載入失敗');
    }
  }, []);

  useEffect(() => { load(); }, [load]);

  async function openPerms(p: AbProfile) {
    setPermAb(p);
    setTarget('');
    setShareType('user');
    setPerm('read');
    try {
      setPerms(await api.listAbPermissions(p.guid));
    } catch (err) {
      setError(err instanceof Error ? err.message : '載入權限失敗');
    }
  }

  async function addShare(e: React.FormEvent) {
    e.preventDefault();
    if (!permAb) return;
    try {
      await api.shareAb(permAb.guid, { share_type: shareType, target, perm });
      setPerms(await api.listAbPermissions(permAb.guid));
      setTarget('');
    } catch (err) {
      setError(err instanceof Error ? err.message : '共享失敗');
    }
  }

  async function removeShare(p: AbPermission) {
    if (!permAb) return;
    try {
      await api.unshareAb(permAb.guid, { share_type: p.share_type, target: p.target_name || '', perm: p.perm });
      setPerms(await api.listAbPermissions(permAb.guid));
    } catch (err) {
      setError(err instanceof Error ? err.message : '移除失敗');
    }
  }

  async function openContent(p: AbProfile) {
    setContentAb(p);
    setNewTag('');
    setNewPeer({ peer_id: '', alias: '', username: '', hostname: '', platform: '', tags: [] });
    try {
      const [t, pe] = await Promise.all([api.listTags(p.guid), api.listPeers(p.guid)]);
      setTags(t.tags);
      setPeers(pe.peers);
    } catch (err) {
      setError(err instanceof Error ? err.message : '載入通訊錄內容失敗');
    }
  }

  async function addTag(e: React.FormEvent) {
    e.preventDefault();
    if (!contentAb || !newTag.trim()) return;
    try {
      await api.addTag(contentAb.guid, { name: newTag.trim() });
      setTags((await api.listTags(contentAb.guid)).tags);
      setNewTag('');
    } catch (err) {
      setError(err instanceof Error ? err.message : '新增標籤失敗');
    }
  }

  async function removeTag(t: AbTag) {
    if (!contentAb) return;
    try {
      await api.deleteTag(contentAb.guid, { name: t.name });
      setTags((await api.listTags(contentAb.guid)).tags);
    } catch (err) {
      setError(err instanceof Error ? err.message : '刪除標籤失敗');
    }
  }

  async function addPeer(e: React.FormEvent) {
    e.preventDefault();
    if (!contentAb || !newPeer.peer_id.trim()) return;
    try {
      await api.addPeer(contentAb.guid, newPeer);
      setPeers((await api.listPeers(contentAb.guid)).peers);
      setNewPeer({ peer_id: '', alias: '', username: '', hostname: '', platform: '', tags: [] });
    } catch (err) {
      setError(err instanceof Error ? err.message : '新增聯絡人失敗');
    }
  }

  async function removePeer(p: AbPeer) {
    if (!contentAb) return;
    try {
      await api.deletePeer(contentAb.guid, { peer_id: p.peer_id });
      setPeers((await api.listPeers(contentAb.guid)).peers);
    } catch (err) {
      setError(err instanceof Error ? err.message : '刪除聯絡人失敗');
    }
  }

  return (
    <div>
      <h2>通訊錄</h2>
      {error && <div className="status error">{error}</div>}
      <div className="card">
        <table>
          <thead>
            <tr><th>名稱</th><th>GUID</th><th>擁有者</th><th>型態</th><th>內容</th><th>共享</th></tr>
          </thead>
          <tbody>
            {profiles.map((p) => (
              <tr key={p.guid}>
                <td>{p.name}</td>
                <td style={{ fontSize: 12 }}>{p.guid}</td>
                <td>{p.owner_user_id ?? '-'}</td>
                <td>{p.is_shared ? '共享' : '個人'}</td>
                <td><button className="btn sm" onClick={() => openContent(p)}>內容</button></td>
                <td><button className="btn sm" onClick={() => openPerms(p)}>共享權限</button></td>
              </tr>
            ))}
            {profiles.length === 0 && (
              <tr><td colSpan={6} style={{ textAlign: 'center', color: '#9ca3af' }}>暫無通訊錄</td></tr>
            )}
          </tbody>
        </table>
      </div>

      {permAb && (
        <div style={{ position: 'fixed', inset: 0, background: 'rgba(0,0,0,.5)', display: 'flex', alignItems: 'center', justifyContent: 'center', zIndex: 100 }}>
          <div className="card" style={{ maxWidth: 520, width: '100%', padding: 20 }}>
            <h3>共享權限 — {permAb.name}</h3>
            <form onSubmit={addShare} style={{ display: 'flex', gap: 8, marginBottom: 12, flexWrap: 'wrap' }}>
              <select value={shareType} onChange={(e) => setShareType(e.target.value)}>
                <option value="user">使用者</option>
                <option value="everyone">所有人</option>
              </select>
              {shareType === 'user' && (
                <input value={target} onChange={(e) => setTarget(e.target.value)} placeholder="使用者 GUID" required />
              )}
              <select value={perm} onChange={(e) => setPerm(e.target.value)}>
                <option value="read">唯讀</option>
                <option value="write">讀寫</option>
                <option value="control">完全控制</option>
              </select>
              <button className="btn primary" type="submit">新增</button>
            </form>
            <table>
              <thead>
                <tr><th>對象</th><th>型態</th><th>權限</th><th>操作</th></tr>
              </thead>
              <tbody>
                {perms.map((p, i) => (
                  <tr key={i}>
                    <td>{p.share_type === 'everyone' ? '所有人' : (p.target_name || p.target_id || '-')}</td>
                    <td>{p.share_type}</td>
                    <td>{p.perm}</td>
                    <td><button className="btn sm danger" onClick={() => removeShare(p)}>移除</button></td>
                  </tr>
                ))}
                {perms.length === 0 && (
                  <tr><td colSpan={4} style={{ textAlign: 'center', color: '#9ca3af' }}>尚未共享</td></tr>
                )}
              </tbody>
            </table>
            <div style={{ marginTop: 12 }}>
              <button className="btn" onClick={() => setPermAb(null)}>關閉</button>
            </div>
          </div>
        </div>
      )}

      {contentAb && (
        <div style={{ position: 'fixed', inset: 0, background: 'rgba(0,0,0,.5)', display: 'flex', alignItems: 'center', justifyContent: 'center', zIndex: 100 }}>
          <div className="card" style={{ maxWidth: 640, width: '100%', padding: 20, maxHeight: '80vh', overflowY: 'auto' }}>
            <h3>通訊錄內容 — {contentAb.name}</h3>

            <h4 style={{ marginTop: 12 }}>標籤</h4>
            <form onSubmit={addTag} style={{ display: 'flex', gap: 8, marginBottom: 8 }}>
              <input value={newTag} onChange={(e) => setNewTag(e.target.value)} placeholder="新標籤名稱" />
              <button className="btn sm primary" type="submit">新增</button>
            </form>
            <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', marginBottom: 12 }}>
              {tags.map((t) => (
                <span key={t.name} className="badge" style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                  {t.name}
                  <button className="btn sm" onClick={() => removeTag(t)}>✕</button>
                </span>
              ))}
              {tags.length === 0 && <span style={{ color: '#9ca3af', fontSize: 12 }}>無標籤</span>}
            </div>

            <h4>聯絡人</h4>
            <form onSubmit={addPeer} style={{ display: 'grid', gridTemplateColumns: '1fr 1fr 1fr 1fr auto', gap: 8, marginBottom: 12 }}>
              <input value={newPeer.peer_id} onChange={(e) => setNewPeer({ ...newPeer, peer_id: e.target.value })} placeholder="ID *" required />
              <input value={newPeer.alias} onChange={(e) => setNewPeer({ ...newPeer, alias: e.target.value })} placeholder="別名" />
              <input value={newPeer.username} onChange={(e) => setNewPeer({ ...newPeer, username: e.target.value })} placeholder="帳號" />
              <input value={newPeer.hostname} onChange={(e) => setNewPeer({ ...newPeer, hostname: e.target.value })} placeholder="主機名" />
              <button className="btn sm primary" type="submit">新增</button>
            </form>
            <table>
              <thead>
                <tr><th>ID</th><th>別名</th><th>帳號</th><th>主機名</th><th>操作</th></tr>
              </thead>
              <tbody>
                {peers.map((p) => (
                  <tr key={p.peer_id}>
                    <td>{p.peer_id}</td>
                    <td>{p.alias || '-'}</td>
                    <td>{p.username || '-'}</td>
                    <td>{p.hostname || '-'}</td>
                    <td><button className="btn sm danger" onClick={() => removePeer(p)}>刪除</button></td>
                  </tr>
                ))}
                {peers.length === 0 && (
                  <tr><td colSpan={5} style={{ textAlign: 'center', color: '#9ca3af' }}>無聯絡人</td></tr>
                )}
              </tbody>
            </table>

            <div style={{ marginTop: 12 }}>
              <button className="btn" onClick={() => setContentAb(null)}>關閉</button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

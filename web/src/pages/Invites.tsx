import { useCallback, useEffect, useState } from 'react';
import { api, Invite } from '../api';

export default function Invites() {
  const [invites, setInvites] = useState<Invite[]>([]);
  const [error, setError] = useState('');
  const [ok, setOk] = useState('');
  const [name, setName] = useState('');
  const [email, setEmail] = useState('');
  const [isAdmin, setIsAdmin] = useState(false);
  const [lastLink, setLastLink] = useState('');

  const load = useCallback(async () => {
    try {
      setInvites(await api.listInvites());
    } catch (err) {
      setError(err instanceof Error ? err.message : '載入失敗');
    }
  }, []);

  useEffect(() => { load(); }, [load]);

  async function create(e: React.FormEvent) {
    e.preventDefault();
    setError('');
    setOk('');
    try {
      const resp = await api.createInvite({ name, email, is_admin: isAdmin });
      setLastLink(`${window.location.origin}${resp.link}`);
      setOk(`邀請已建立：${resp.name}`);
      setName(''); setEmail(''); setIsAdmin(false);
      load();
    } catch (err) {
      setError(err instanceof Error ? err.message : '建立失敗');
    }
  }

  async function revoke(inv: Invite) {
    if (!confirm(`確定撤銷邀請 ${inv.name}？`)) return;
    try {
      await api.revokeInvite(inv.token);
      load();
    } catch (err) {
      setError(err instanceof Error ? err.message : '撤銷失敗');
    }
  }

  async function copyLink(token: string) {
    const url = `${window.location.origin}/register?token=${token}`;
    try {
      await navigator.clipboard.writeText(url);
      setOk('邀請連結已複製');
    } catch {
      setLastLink(url);
    }
  }

  return (
    <div>
      <h2>使用者邀請</h2>
      {error && <div className="status error">{error}</div>}
      {ok && <div className="status ok">{ok}</div>}

      <form className="card" onSubmit={create} style={{ maxWidth: 480 }}>
        <h3>建立邀請</h3>
        <div>
          <label>名稱</label>
          <input value={name} onChange={(e) => setName(e.target.value)} placeholder="受邀者名稱" required />
        </div>
        <div>
          <label>Email（選填）</label>
          <input value={email} onChange={(e) => setEmail(e.target.value)} placeholder="name@example.com" />
        </div>
        <div>
          <label><input type="checkbox" checked={isAdmin} onChange={(e) => setIsAdmin(e.target.checked)} /> 管理員權限</label>
        </div>
        <button className="btn primary" style={{ marginTop: 12 }}>建立邀請</button>
      </form>

      {lastLink && (
        <div className="card" style={{ marginTop: 12 }}>
          <strong>邀請連結（僅顯示一次）：</strong>
          <div style={{ wordBreak: 'break-all', fontFamily: 'monospace', fontSize: 12, margin: '8px 0' }}>
            {lastLink}
          </div>
          <button className="btn sm" onClick={() => navigator.clipboard.writeText(lastLink)}>複製</button>
        </div>
      )}

      <div className="card" style={{ marginTop: 12 }}>
        <table>
          <thead>
            <tr><th>名稱</th><th>Email</th><th>型態</th><th>到期</th><th>狀態</th><th>操作</th></tr>
          </thead>
          <tbody>
            {invites.map((inv) => (
              <tr key={inv.token}>
                <td>{inv.name}</td>
                <td>{inv.email || '-'}</td>
                <td>{inv.is_admin ? '管理員' : '一般'}</td>
                <td style={{ fontSize: 12 }}>{inv.expires_at}</td>
                <td>{inv.used ? '已使用' : '待使用'}</td>
                <td>
                  {!inv.used && (
                    <>
                      <button className="btn sm" onClick={() => copyLink(inv.token)}>複製連結</button>
                      <button className="btn sm danger" onClick={() => revoke(inv)}>撤銷</button>
                    </>
                  )}
                </td>
              </tr>
            ))}
            {invites.length === 0 && (
              <tr><td colSpan={6} style={{ textAlign: 'center', color: '#9ca3af' }}>尚無邀請</td></tr>
            )}
          </tbody>
        </table>
      </div>
    </div>
  );
}

import { useState } from 'react';
import { useNavigate, useSearchParams } from 'react-router-dom';

export default function Register() {
  const [params] = useSearchParams();
  const token = params.get('token') || '';
  const [name, setName] = useState('');
  const [password, setPassword] = useState('');
  const [error, setError] = useState('');
  const [ok, setOk] = useState('');
  const nav = useNavigate();

  async function onSubmit(e: React.FormEvent) {
    e.preventDefault();
    setError('');
    setOk('');
    try {
      const res = await fetch('/api/invite/register', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ token, name, password }),
      });
      const data = await res.json().catch(() => null);
      if (!res.ok) {
        setError(data?.error || `HTTP ${res.status}`);
        return;
      }
      setOk(`註冊成功：${data.name}，請前往登入`);
      setTimeout(() => nav('/login'), 1500);
    } catch (err) {
      setError(err instanceof Error ? err.message : '註冊失敗');
    }
  }

  return (
    <div className="login-wrap">
      <form className="login-card" onSubmit={onSubmit}>
        <h1>受邀註冊</h1>
        <label>名稱</label>
        <input value={name} onChange={(e) => setName(e.target.value)} autoFocus required />
        <label>密碼</label>
        <input type="password" value={password} onChange={(e) => setPassword(e.target.value)} required />
        <button className="btn primary" style={{ width: '100%', padding: 10 }}>註冊</button>
        {error && <div className="status error">{error}</div>}
        {ok && <div className="status ok">{ok}</div>}
      </form>
    </div>
  );
}

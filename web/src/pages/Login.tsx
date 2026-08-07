import { useState } from 'react';
import { useNavigate } from 'react-router-dom';
import { api, setSession, setToken } from '../api';

export default function Login() {
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const [error, setError] = useState('');
  const [loading, setLoading] = useState(false);
  const nav = useNavigate();

  async function onSubmit(e: React.FormEvent) {
    e.preventDefault();
    setError('');
    setLoading(true);
    try {
      const resp = await api.adminLogin(username, password);
      setToken(resp.access_token);
      setSession(resp.user);
      nav('/');
    } catch (err) {
      setError(err instanceof Error ? err.message : '登入失敗');
    } finally {
      setLoading(false);
    }
  }

  return (
    <div className="login-wrap">
      <form className="login-card" onSubmit={onSubmit}>
        <h1>RustDesk Server 管理後台</h1>
        <label>帳號</label>
        <input value={username} onChange={(e) => setUsername(e.target.value)} autoFocus />
        <label>密碼</label>
        <input type="password" value={password} onChange={(e) => setPassword(e.target.value)} />
        <button className="btn primary" disabled={loading} style={{ width: '100%', padding: 10 }}>
          {loading ? '登入中…' : '登入'}
        </button>
        {error && <div className="status error">{error}</div>}
      </form>
    </div>
  );
}

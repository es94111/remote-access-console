import { useEffect, useState } from 'react';
import { useNavigate, useSearchParams } from 'react-router-dom';
import Icon from '../components/Icon';
import { Alert } from '../components/Feedback';
import { Field, SubmitButton } from '../components/Form';

export default function Register() {
  const [params] = useSearchParams();
  // 邀請碼只保留在 state：進頁即用 history.replaceState 把 `?token=` 從網址
  // 清掉，避免殘留於瀏覽器歷史紀錄、書籤與伺服器 access log（見 C-07）。
  const [token] = useState(() => params.get('token') || '');
  useEffect(() => {
    if (window.location.search.includes('token=')) {
      window.history.replaceState(null, '', window.location.pathname);
    }
  }, []);
  const [name, setName] = useState('');
  const [password, setPassword] = useState('');
  const [error, setError] = useState('');
  const [ok, setOk] = useState('');
  const [loading, setLoading] = useState(false);
  const nav = useNavigate();

  async function onSubmit(e: React.FormEvent) {
    e.preventDefault();
    setError('');
    setOk('');
    setLoading(true);
    try {
      const res = await fetch('/api/invite/register', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ token, name, password }),
      });
      const data = await res.json().catch(() => null);
      if (!res.ok) {
        setError(data?.error || `註冊失敗（HTTP ${res.status}），請確認邀請連結是否仍有效`);
        return;
      }
      setOk(`註冊成功：${data.name}，即將前往登入頁`);
      setTimeout(() => nav('/login'), 1500);
    } catch (err) {
      setError(err instanceof Error ? err.message : '註冊失敗，請稍後再試');
    } finally {
      setLoading(false);
    }
  }

  return (
    <div className="auth">
      <div className="auth__card">
        <div className="auth__brand">
          <span className="auth__mark auth__mark--chip"><Icon name="mail" size={22} /></span>
          <div>
            <h1 className="auth__title">受邀註冊</h1>
            <p className="auth__desc">建立你的 RustDesk Server 帳號</p>
          </div>
        </div>

        {!token && (
          <Alert tone="warning">
            網址中缺少邀請碼，請使用管理員提供的完整邀請連結開啟本頁。
          </Alert>
        )}
        {error && <Alert tone="error">{error}</Alert>}
        {ok && <Alert tone="success">{ok}</Alert>}

        <form className="auth__form" onSubmit={onSubmit}>
          <Field
            label="名稱"
            value={name}
            onChange={(e) => setName(e.target.value)}
            autoComplete="username"
            hint="登入時使用的帳號名稱"
            autoFocus
            required
          />
          <Field
            label="密碼"
            type="password"
            value={password}
            onChange={(e) => setPassword(e.target.value)}
            autoComplete="new-password"
            hint="請設定足夠長度的密碼，實際規則依伺服器登入策略而定"
            required
          />
          <SubmitButton loading={loading} loadingText="註冊中…" block>建立帳號</SubmitButton>
        </form>
      </div>
    </div>
  );
}

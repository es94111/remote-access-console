import { useEffect, useState } from 'react';
import { useNavigate } from 'react-router-dom';
import { api, setSession, setToken } from '../api';
import Icon from '../components/Icon';
import { Alert } from '../components/Feedback';
import { Field, SubmitButton } from '../components/Form';

export default function Login() {
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const [showPassword, setShowPassword] = useState(false);
  const [oauth, setOauth] = useState(false);
  const [error, setError] = useState('');
  const [loading, setLoading] = useState(false);
  const nav = useNavigate();

  useEffect(() => {
    const raw = sessionStorage.getItem('rustdesk_sso_result');
    if (raw) {
      sessionStorage.removeItem('rustdesk_sso_result');
      try {
        const result = JSON.parse(raw);
        setToken(result.access_token);
        setSession(result.user);
        nav('/');
        return;
      } catch {
        setError('SSO 登入結果無法解析，請重新登入');
      }
    }
    api.loginOptions().then((options) => setOauth(options.oauth)).catch(() => setOauth(false));
  }, [nav]);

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
      setError(err instanceof Error ? err.message : '登入失敗，請確認帳號密碼後再試一次');
    } finally {
      setLoading(false);
    }
  }

  function startSso() {
    window.location.href = '/api/oauth/redirect';
  }

  return (
    <div className="auth">
      <div className="auth__card">
        <div className="auth__brand">
          <span className="auth__mark"><Icon name="wifi" size={22} /></span>
          <div>
            <h1 className="auth__title">RustDesk Server 管理主控台</h1>
            <p className="auth__desc">請以管理員帳號登入以管理使用者與設備</p>
          </div>
        </div>

        {error && <Alert tone="error">{error}</Alert>}

        {oauth && (
          <button type="button" className="btn btn--primary btn--block" onClick={startSso}>
            <Icon name="link" size={16} />使用 SSO 登入
          </button>
        )}

        <form className="auth__form" onSubmit={onSubmit}>
          <Field
            label="帳號"
            value={username}
            onChange={(e) => setUsername(e.target.value)}
            autoComplete="username"
            autoFocus={!oauth}
            required
          />
          <div className="field">
            <Field
              label="密碼"
              type={showPassword ? 'text' : 'password'}
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              autoComplete="current-password"
              required
            />
            <button
              type="button"
              className="btn btn--ghost btn--sm"
              style={{ alignSelf: 'flex-start' }}
              onClick={() => setShowPassword((v) => !v)}
            >
              <Icon name="lock" size={14} />
              {showPassword ? '隱藏密碼' : '顯示密碼'}
            </button>
          </div>
          <SubmitButton loading={loading} loadingText="登入中…" block>登入</SubmitButton>
        </form>

        <p className="auth__footer">連線失敗時請確認伺服器位址與網路狀態</p>
      </div>
    </div>
  );
}

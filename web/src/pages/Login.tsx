import { useEffect, useState } from 'react';
import { useNavigate } from 'react-router-dom';
import { api, setSession, setToken } from '../api';
import BrandMark from '../components/BrandMark';
import LegalNotice from '../components/LegalNotice';
import Icon from '../components/Icon';
import { Alert } from '../components/Feedback';
import { Field, SubmitButton } from '../components/Form';

export default function Login() {
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const [showPassword, setShowPassword] = useState(false);
  const [tfaCode, setTfaCode] = useState('');
  const [tfaRequired, setTfaRequired] = useState(false);
  /** SAML 登入後 TOTP 續接用的 secret（存於 sessionStorage 'rustdesk_sso_mfa'，不顯示於畫面）。 */
  const [samlMfaSecret, setSamlMfaSecret] = useState('');
  const [emailCheck, setEmailCheck] = useState(false);
  const [verificationCode, setVerificationCode] = useState('');
  const [oauth, setOauth] = useState(false);
  const [saml, setSaml] = useState(false);
  const [brand, setBrand] = useState<{ app_name: string; logo_url: string; login_subtitle: string } | null>(null);
  const [error, setError] = useState('');
  const [loading, setLoading] = useState(false);
  const nav = useNavigate();

  useEffect(() => {
    // SAML 登入後 TOTP 續接：後端把 {secret, username} 寫進 sessionStorage，取後立即移除。
    const mfaRaw = sessionStorage.getItem('rustdesk_sso_mfa');
    if (mfaRaw) {
      sessionStorage.removeItem('rustdesk_sso_mfa');
      try {
        const mfa = JSON.parse(mfaRaw);
        if (mfa.username) setUsername(mfa.username);
        if (mfa.secret) {
          setSamlMfaSecret(mfa.secret);
          setTfaRequired(true);
        }
      } catch {
        setError('SAML 兩步驟驗證資料無法解析，請重新登入');
      }
    }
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
    api.loginOptions().then((options) => {
      setOauth(options.oauth);
      setSaml(!!options.saml);
    }).catch(() => {
      setOauth(false);
      setSaml(false);
    });
    api.getBranding().then((b) => setBrand(b)).catch(() => setBrand(null));
  }, [nav]);

  async function onSubmit(e: React.FormEvent) {
    e.preventDefault();
    setError('');
    setLoading(true);
    try {
      if (samlMfaSecret) {
        // SAML + TOTP 續接：不走 adminLogin，改以 secret + 驗證碼續接 /login。
        const resp = await api.samlMfaLogin(samlMfaSecret, username, tfaCode);
        setToken(resp.access_token!);
        setSession(resp.user!);
        nav('/');
        return;
      }
      const resp = await api.adminLogin(
        username,
        password,
        tfaRequired ? tfaCode : undefined,
        emailCheck ? verificationCode : undefined,
      );
      if (resp.type === 'tfa_required') {
        setTfaRequired(true);
        setTfaCode('');
        return;
      }
      if (resp.type === 'email_check') {
        setEmailCheck(true);
        setVerificationCode('');
        return;
      }
      setToken(resp.access_token!);
      setSession(resp.user!);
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
  function startSaml() {
    window.location.href = '/api/saml/redirect';
  }

  const brandName = brand?.app_name?.trim() || 'RustDesk Server';
  const subtitle = brand?.login_subtitle?.trim() || '請以管理員帳號登入以管理使用者與設備';
  const ssoAvailable = oauth || saml;

  return (
    <div className="auth">
      <div className="auth__card">
        <div className="auth__brand">
          <span className="auth__mark">
            {brand?.logo_url ? (
              <img src={brand.logo_url} alt="" style={{ maxHeight: 44, maxWidth: 44, objectFit: 'contain' }} />
            ) : (
              <BrandMark size={44} />
            )}
          </span>
          <div>
            <h1 className="auth__title">{brandName} 管理主控台</h1>
            <p className="auth__desc">{subtitle}</p>
          </div>
        </div>

        {error && <Alert tone="error">{error}</Alert>}

        {oauth && (
          <button type="button" className="btn btn--primary btn--block" onClick={startSso}>
            <Icon name="link" size={16} />使用 SSO 登入
          </button>
        )}
        {saml && (
          <button type="button" className="btn btn--primary btn--block" onClick={startSaml}>
            <Icon name="link" size={16} />使用 SAML 登入
          </button>
        )}

        <form className="auth__form" onSubmit={onSubmit}>
          <Field
            label="帳號"
            value={username}
            onChange={(e) => setUsername(e.target.value)}
            autoComplete="username"
            autoFocus={!ssoAvailable && !tfaRequired && !emailCheck}
            disabled={tfaRequired || emailCheck}
            required
          />
          {tfaRequired ? (
            <Field
              label="兩步驟驗證碼"
              value={tfaCode}
              onChange={(e) => setTfaCode(e.target.value)}
              inputMode="numeric"
              autoComplete="one-time-code"
              autoFocus
              placeholder="6 位驗證碼"
              hint="請輸入驗證器應用程式（如 Google Authenticator）顯示的 6 位驗證碼"
              required
            />
          ) : emailCheck ? (
            <Field
              label="Email 驗證碼"
              value={verificationCode}
              onChange={(e) => setVerificationCode(e.target.value)}
              inputMode="numeric"
              autoComplete="one-time-code"
              autoFocus
              placeholder="6 位驗證碼"
              hint="已寄送驗證碼到您的 Email，5 分鐘內有效"
              required
            />
          ) : (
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
          )}
          <SubmitButton loading={loading} loadingText="登入中…" block>
            {tfaRequired || emailCheck ? '驗證並登入' : '登入'}
          </SubmitButton>
        </form>

        <p className="auth__footer">連線失敗時請確認伺服器位址與網路狀態</p>
        <LegalNotice className="auth__legal" />
      </div>
    </div>
  );
}

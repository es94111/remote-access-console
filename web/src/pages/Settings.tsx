import { useCallback, useEffect, useState } from 'react';
import { api, LoginPolicy, SmtpConfig } from '../api';
import Icon from '../components/Icon';
import { Alert, ErrorState } from '../components/Feedback';
import { CheckField, Field, SubmitButton } from '../components/Form';
import { Card, PageHeader, StatusBadge } from '../components/Page';

type SectionKey = 'audit' | 'tfa' | 'policy' | 'smtp' | 'smtpTest';

export default function Settings() {
  const [days, setDays] = useState(90);
  const [tfaEnforced, setTfaEnforced] = useState(false);
  const [policy, setPolicy] = useState<LoginPolicy>({
    password_min_length: 8, password_require_special: false, login_max_attempts: 10,
  });
  const [smtp, setSmtp] = useState<SmtpConfig>({
    smtp_host: '', smtp_port: 587, smtp_user: '', smtp_from: '', configured: false,
  });
  const [smtpPass, setSmtpPass] = useState('');
  const [smtpTestTo, setSmtpTestTo] = useState('');

  const [loadError, setLoadError] = useState('');
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');
  const [busy, setBusy] = useState<SectionKey | null>(null);
  const [saved, setSaved] = useState<SectionKey | null>(null);
  const [savedText, setSavedText] = useState('');

  const load = useCallback(async () => {
    setLoading(true);
    setLoadError('');
    try {
      const [ret, tf, pol, sm] = await Promise.all([
        api.getAuditRetention(), api.getTfaEnforced(), api.getLoginPolicy(), api.getSmtpConfig(),
      ]);
      setDays(ret.audit_retention_days);
      setTfaEnforced(tf.tfa_enforced);
      setPolicy(pol);
      setSmtp(sm);
    } catch (err) {
      setLoadError(err instanceof Error ? err.message : '無法讀取伺服器設定');
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => { load(); }, [load]);

  /** 送出、顯示成功訊息，並在數秒後自動收起，避免畫面殘留舊狀態。 */
  function submitter(key: SectionKey, fn: () => Promise<string>) {
    return async (e: React.FormEvent) => {
      e.preventDefault();
      setError('');
      setSaved(null);
      setBusy(key);
      try {
        const message = await fn();
        setSavedText(message);
        setSaved(key);
        setTimeout(() => setSaved((cur) => (cur === key ? null : cur)), 4000);
      } catch (err) {
        setError(err instanceof Error ? err.message : '儲存失敗，請稍後再試');
      } finally {
        setBusy(null);
      }
    };
  }

  const saveAudit = submitter('audit', async () => {
    const resp = await api.setAuditRetention(days);
    setDays(resp.audit_retention_days);
    return '審計日誌保留天數已更新';
  });

  const saveTfa = submitter('tfa', async () => {
    await api.setTfaEnforced(tfaEnforced);
    return '2FA 強制設定已更新';
  });

  const savePolicy = submitter('policy', async () => {
    await api.setLoginPolicy(policy);
    return '登入策略已更新';
  });

  const saveSmtp = submitter('smtp', async () => {
    await api.setSmtpConfig({ ...smtp, smtp_pass: smtpPass });
    setSmtpPass('');
    setSmtp(await api.getSmtpConfig());
    return 'SMTP 設定已更新';
  });

  const testSmtp = submitter('smtpTest', async () => {
    const resp = await api.testSmtp(smtpTestTo);
    return `測試信已寄出至 ${resp.to}`;
  });

  function actions(key: SectionKey, label = '儲存') {
    return (
      <div className="form-actions">
        <SubmitButton loading={busy === key} loadingText="儲存中…">{label}</SubmitButton>
        {saved === key && (
          <span className="badge badge--success">
            <Icon name="check" size={13} />{savedText}
          </span>
        )}
      </div>
    );
  }

  if (loading) {
    return (
      <>
        <PageHeader title="設定" description="伺服器層級的安全性與通知設定。" />
        <div className="card" aria-busy="true">
          <span className="sr-only" role="status">載入設定中…</span>
          <div className="skeleton-table">
            {Array.from({ length: 4 }, (_, i) => (
              <span className="skeleton skeleton--row" key={i} style={{ width: `${70 - i * 10}%` }} />
            ))}
          </div>
        </div>
      </>
    );
  }

  if (loadError) {
    return (
      <>
        <PageHeader title="設定" description="伺服器層級的安全性與通知設定。" />
        <div className="card"><ErrorState message={loadError} onRetry={load} /></div>
      </>
    );
  }

  return (
    <>
      <PageHeader title="設定" description="伺服器層級的安全性與通知設定，變更後立即生效。" />

      {error && <Alert tone="error">{error}</Alert>}

      <div className="stack" style={{ maxWidth: 640 }}>
        <Card title="審計日誌輪替" description="超過指定天數的審計日誌會由背景任務自動刪除。">
          <form onSubmit={saveAudit}>
            <Field
              label="保留天數"
              type="number"
              min={1}
              max={3650}
              value={days}
              onChange={(e) => setDays(Number(e.target.value))}
              hint="範圍 1–3650 天。設得越長，資料庫佔用越大。"
              required
            />
            {actions('audit')}
          </form>
        </Card>

        <Card title="兩步驟驗證" description="提高帳號安全性的全域開關。">
          <form onSubmit={saveTfa}>
            <CheckField
              label="強制所有使用者啟用 2FA"
              hint="開啟後，尚未設定 2FA 的使用者將無法登入，直到完成綁定。"
              checked={tfaEnforced}
              onChange={(e) => setTfaEnforced(e.target.checked)}
            />
            {actions('tfa')}
          </form>
        </Card>

        <Card title="登入策略" description="密碼強度與登入失敗鎖定規則。">
          <form onSubmit={savePolicy}>
            <div className="stack">
              <Field
                label="密碼最小長度"
                type="number"
                min={4}
                max={64}
                value={policy.password_min_length}
                onChange={(e) => setPolicy({ ...policy, password_min_length: Number(e.target.value) })}
                required
              />
              <CheckField
                label="密碼需包含特殊字元"
                checked={policy.password_require_special}
                onChange={(e) => setPolicy({ ...policy, password_require_special: e.target.checked })}
              />
              <Field
                label="5 分鐘內最大失敗登入次數"
                type="number"
                min={1}
                max={100}
                value={policy.login_max_attempts}
                onChange={(e) => setPolicy({ ...policy, login_max_attempts: Number(e.target.value) })}
                hint="超過此次數後，該來源會被暫時封鎖。"
                required
              />
            </div>
            {actions('policy')}
          </form>
        </Card>

        <Card
          title="SMTP 寄信"
          description="用於寄送 Email 登入驗證碼與系統通知。"
          actions={
            <StatusBadge tone={smtp.configured ? 'success' : 'warning'}>
              {smtp.configured ? '已設定' : '未設定'}
            </StatusBadge>
          }
        >
          {!smtp.configured && (
            <Alert tone="warning">尚未設定 SMTP，Email 登入驗證碼功能無法使用。</Alert>
          )}
          <form onSubmit={saveSmtp}>
            <div className="stack">
              <Field
                label="主機"
                value={smtp.smtp_host}
                onChange={(e) => setSmtp({ ...smtp, smtp_host: e.target.value })}
                placeholder="smtp.example.com"
                autoComplete="off"
                mono
              />
              <Field
                label="連接埠"
                type="number"
                min={1}
                max={65535}
                value={smtp.smtp_port}
                onChange={(e) => setSmtp({ ...smtp, smtp_port: Number(e.target.value) })}
                hint="常見為 587（STARTTLS）或 465（SSL）。"
              />
              <Field
                label="帳號"
                value={smtp.smtp_user}
                onChange={(e) => setSmtp({ ...smtp, smtp_user: e.target.value })}
                autoComplete="off"
              />
              <Field
                label="密碼"
                type="password"
                value={smtpPass}
                onChange={(e) => setSmtpPass(e.target.value)}
                autoComplete="new-password"
                hint="留空表示不變更現有密碼。"
              />
              <Field
                label="寄件人"
                type="email"
                value={smtp.smtp_from}
                onChange={(e) => setSmtp({ ...smtp, smtp_from: e.target.value })}
                placeholder="noreply@example.com"
                mono
              />
            </div>
            {actions('smtp')}
          </form>
        </Card>

        <Card title="SMTP 測試" description="寄一封測試信，確認設定是否正確。">
          <form onSubmit={testSmtp}>
            <Field
              label="收件人"
              type="email"
              inputMode="email"
              value={smtpTestTo}
              onChange={(e) => setSmtpTestTo(e.target.value)}
              placeholder="test@example.com"
              hint="留空則寄到上方設定的寄件人位址。"
            />
            <div className="form-actions">
              <SubmitButton loading={busy === 'smtpTest'} loadingText="寄送中…">
                <Icon name="send" size={16} />寄出測試信
              </SubmitButton>
              {saved === 'smtpTest' && (
                <span className="badge badge--success">
                  <Icon name="check" size={13} />{savedText}
                </span>
              )}
            </div>
          </form>
        </Card>
      </div>
    </>
  );
}

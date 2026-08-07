import { useCallback, useEffect, useState } from 'react';
import { api, LoginPolicy, SmtpConfig } from '../api';

export default function Settings() {
  const [days, setDays] = useState<number>(90);
  const [tfaEnforced, setTfaEnforced] = useState(false);
  const [policy, setPolicy] = useState<LoginPolicy>({ password_min_length: 8, password_require_special: false, login_max_attempts: 10 });
  const [smtp, setSmtp] = useState<SmtpConfig>({ smtp_host: '', smtp_port: 587, smtp_user: '', smtp_from: '', configured: false });
  const [smtpPass, setSmtpPass] = useState('');
  const [smtpTestTo, setSmtpTestTo] = useState('');
  const [error, setError] = useState('');
  const [ok, setOk] = useState('');

  const load = useCallback(async () => {
    try {
      const [ret, tf, pol, sm] = await Promise.all([
        api.getAuditRetention(),
        api.getTfaEnforced(),
        api.getLoginPolicy(),
        api.getSmtpConfig(),
      ]);
      setDays(ret.audit_retention_days);
      setTfaEnforced(tf.tfa_enforced);
      setPolicy(pol);
      setSmtp(sm);
    } catch (err) {
      setError(err instanceof Error ? err.message : '載入失敗');
    }
  }, []);

  useEffect(() => { load(); }, [load]);

  async function saveAudit(e: React.FormEvent) {
    e.preventDefault();
    setError(''); setOk('');
    try {
      const resp = await api.setAuditRetention(days);
      setDays(resp.audit_retention_days);
      setOk('審計輪替已儲存');
    } catch (err) { setError(err instanceof Error ? err.message : '儲存失敗'); }
  }

  async function saveTfa(e: React.FormEvent) {
    e.preventDefault();
    setError(''); setOk('');
    try {
      await api.setTfaEnforced(tfaEnforced);
      setOk('2FA 強制設定已儲存');
    } catch (err) { setError(err instanceof Error ? err.message : '儲存失敗'); }
  }

  async function savePolicy(e: React.FormEvent) {
    e.preventDefault();
    setError(''); setOk('');
    try {
      await api.setLoginPolicy(policy);
      setOk('登入策略已儲存');
    } catch (err) { setError(err instanceof Error ? err.message : '儲存失敗'); }
  }

  async function saveSmtp(e: React.FormEvent) {
    e.preventDefault();
    setError(''); setOk('');
    try {
      await api.setSmtpConfig({ ...smtp, smtp_pass: smtpPass });
      setSmtpPass('');
      const sm = await api.getSmtpConfig();
      setSmtp(sm);
      setOk('SMTP 設定已儲存');
    } catch (err) { setError(err instanceof Error ? err.message : '儲存失敗'); }
  }

  async function testSmtp(e: React.FormEvent) {
    e.preventDefault();
    setError(''); setOk('');
    try {
      const resp = await api.testSmtp(smtpTestTo);
      setOk(`測試信已寄出至 ${resp.to}`);
    } catch (err) { setError(err instanceof Error ? err.message : '寄信失敗'); }
  }

  return (
    <div>
      <h2>設定</h2>
      {error && <div className="status error">{error}</div>}
      {ok && <div className="status ok">{ok}</div>}

      <form className="card" onSubmit={saveAudit} style={{ maxWidth: 480 }}>
        <h3>審計日誌輪替</h3>
        <p style={{ fontSize: 12, color: '#666', marginBottom: 12 }}>
          超過指定天數的審計日誌會被背景任務自動刪除。
        </p>
        <div>
          <label>保留天數</label>
          <input type="number" min={1} max={3650} value={days} onChange={(e) => setDays(Number(e.target.value))} />
        </div>
        <button className="btn primary" style={{ marginTop: 12 }}>儲存</button>
      </form>

      <form className="card" onSubmit={saveTfa} style={{ maxWidth: 480 }}>
        <h3>2FA 強制</h3>
        <p style={{ fontSize: 12, color: '#666', marginBottom: 12 }}>
          強制所有使用者啟用 2FA；未啟用的使用者將無法登入。
        </p>
        <div>
          <label><input type="checkbox" checked={tfaEnforced} onChange={(e) => setTfaEnforced(e.target.checked)} /> 強制啟用 2FA</label>
        </div>
        <button className="btn primary" style={{ marginTop: 12 }}>儲存</button>
      </form>

      <form className="card" onSubmit={savePolicy} style={{ maxWidth: 480 }}>
        <h3>登入策略</h3>
        <div>
          <label>密碼最小長度</label>
          <input type="number" min={4} max={64} value={policy.password_min_length} onChange={(e) => setPolicy({ ...policy, password_min_length: Number(e.target.value) })} />
        </div>
        <div>
          <label><input type="checkbox" checked={policy.password_require_special} onChange={(e) => setPolicy({ ...policy, password_require_special: e.target.checked })} /> 密碼需含特殊字元</label>
        </div>
        <div>
          <label>5 分鐘內最大失敗登入次數</label>
          <input type="number" min={1} max={100} value={policy.login_max_attempts} onChange={(e) => setPolicy({ ...policy, login_max_attempts: Number(e.target.value) })} />
        </div>
        <button className="btn primary" style={{ marginTop: 12 }}>儲存</button>
      </form>

      <form className="card" onSubmit={saveSmtp} style={{ maxWidth: 480 }}>
        <h3>SMTP（Email 寄信）</h3>
        <p style={{ fontSize: 12, color: '#666', marginBottom: 12 }}>
          {smtp.configured ? '✓ 已設定' : '未設定，Email 登入驗證碼功能無法使用'}
        </p>
        <div>
          <label>主機</label>
          <input value={smtp.smtp_host} onChange={(e) => setSmtp({ ...smtp, smtp_host: e.target.value })} placeholder="smtp.example.com" />
        </div>
        <div>
          <label>埠</label>
          <input type="number" value={smtp.smtp_port} onChange={(e) => setSmtp({ ...smtp, smtp_port: Number(e.target.value) })} />
        </div>
        <div>
          <label>帳號</label>
          <input value={smtp.smtp_user} onChange={(e) => setSmtp({ ...smtp, smtp_user: e.target.value })} />
        </div>
        <div>
          <label>密碼（留空表示不變更）</label>
          <input type="password" value={smtpPass} onChange={(e) => setSmtpPass(e.target.value)} />
        </div>
        <div>
          <label>寄件人（From）</label>
          <input value={smtp.smtp_from} onChange={(e) => setSmtp({ ...smtp, smtp_from: e.target.value })} placeholder="noreply@example.com" />
        </div>
        <button className="btn primary" style={{ marginTop: 12 }}>儲存</button>
      </form>

      <form className="card" onSubmit={testSmtp} style={{ maxWidth: 480 }}>
        <h3>SMTP 測試寄信</h3>
        <div>
          <label>收件人（留空寄到寄件人）</label>
          <input value={smtpTestTo} onChange={(e) => setSmtpTestTo(e.target.value)} placeholder="test@example.com" />
        </div>
        <button className="btn" style={{ marginTop: 12 }}>寄測試信</button>
      </form>
    </div>
  );
}

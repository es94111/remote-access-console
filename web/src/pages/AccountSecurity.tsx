import { useEffect, useState, type FormEvent } from 'react';
import { QRCodeSVG } from 'qrcode.react';
import { api, logoutAndRedirect } from '../api';
import { Alert } from '../components/Feedback';
import { Field } from '../components/Form';
import { Card, PageHeader } from '../components/Page';

export default function AccountSecurity() {
  const [account, setAccount] = useState<{ enabled: boolean; sso_reauthenticated: boolean }>();
  const [pending, setPending] = useState<{ secret: string; otpauth_uri: string }>();
  const [proof, setProof] = useState('');
  const [code, setCode] = useState('');
  const [codes, setCodes] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');

  useEffect(() => {
    let active = true;
    api.myTfa().then((data) => { if (active) setAccount(data); })
      .catch((err: unknown) => { if (active) setError(err instanceof Error ? err.message : '無法取得帳號設定'); });
    return () => { active = false; };
  }, []);

  async function run(action: () => Promise<void>) {
    if (busy) return;
    setBusy(true);
    setError('');
    try {
      await action();
    } catch (err) {
      setError(err instanceof Error ? err.message : '帳號設定更新失敗');
    } finally {
      setBusy(false);
    }
  }

  function prepare(event: FormEvent) {
    event.preventDefault();
    void run(async () => {
      setPending(await api.prepareMyTfa(proof));
      setProof('');
    });
  }

  function confirm(event: FormEvent) {
    event.preventDefault();
    void run(async () => {
      const result = await api.confirmMyTfa(code);
      setCodes(result.codes);
      setCode('');
      setPending(undefined);
    });
  }

  return <>
    <PageHeader title="帳號安全" />
    {error && <Alert tone="error">{error}</Alert>}
    <Card title="雙因素驗證">
      {codes.length > 0 ? (
        <div className="stack">
          <p>請保存下列備用碼，每組只能使用一次。更新設定後請重新登入。</p>
          <ul>{codes.map((value) => <li key={value}><code>{value}</code></li>)}</ul>
          <button className="btn btn--primary" type="button" onClick={() => void logoutAndRedirect()}>我已保存，重新登入</button>
        </div>
      ) : pending ? (
        <form className="stack" onSubmit={confirm}>
          <p>掃描 QR Code 或手動輸入密鑰，再輸入驗證器產生的六位數代碼。</p>
          <div><QRCodeSVG value={pending.otpauth_uri} title="雙因素驗證設定" /></div>
          <code>{pending.secret}</code>
          <Field label="新驗證碼" required inputMode="numeric" autoComplete="one-time-code" maxLength={6}
            value={code} onChange={(event) => setCode(event.target.value)} />
          <button className="btn btn--primary" type="submit" disabled={busy || code.length !== 6}>確認設定</button>
        </form>
      ) : account ? (
        <form className="stack" onSubmit={prepare}>
          <p>{account.enabled ? '已啟用雙因素驗證。' : '尚未啟用雙因素驗證。'}</p>
          {account.enabled || !account.sso_reauthenticated ? (
            <Field label={account.enabled ? '目前的驗證碼' : '目前的密碼'} required
              type={account.enabled ? 'text' : 'password'}
              inputMode={account.enabled ? 'numeric' : undefined}
              autoComplete={account.enabled ? 'one-time-code' : 'current-password'}
              value={proof} onChange={(event) => setProof(event.target.value)} />
          ) : <p>已重新驗證 SSO 身分。</p>}
          <div className="btn-group">
            <button className="btn btn--primary" type="submit" disabled={busy}>{account.enabled ? '更新雙因素驗證' : '啟用雙因素驗證'}</button>
            {account.enabled && <button className="btn" type="button" disabled={busy || !proof.trim()} onClick={() => run(async () => {
              await api.disableMyTfa(proof);
              await logoutAndRedirect();
            })}>停用並重新登入</button>}
          </div>
        </form>
      ) : !error && <p role="status">載入帳號設定中…</p>}
    </Card>
  </>;
}

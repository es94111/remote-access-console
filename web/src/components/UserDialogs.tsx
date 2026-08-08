import { useState } from 'react';
import { QRCodeSVG } from 'qrcode.react';
import { User } from '../api';
import Icon from './Icon';
import Modal from './Modal';
import { Alert } from './Feedback';
import { Field, SubmitButton } from './Form';

interface TfaDialogProps {
  user: User;
  data: { secret: string; otpauth_uri: string } | null;
  onConfirm: (code: string) => Promise<void>;
  onClose: () => void;
}

/** 設定 2FA：顯示 QR Code 供掃描快速加入，並提供手動輸入密鑰與驗證碼確認。 */
export function TfaDialog({ user, data, onConfirm, onClose }: TfaDialogProps) {
  const [code, setCode] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError('');
    try {
      await onConfirm(code);
    } catch (err) {
      setError(err instanceof Error ? err.message : '驗證碼不正確，請確認裝置時間後重試');
    } finally {
      setBusy(false);
    }
  }

  return (
    <Modal
      title={`設定兩步驟驗證 — ${user.name}`}
      description="以驗證器 App 掃描 QR Code，或手動輸入密鑰，再填入 App 顯示的 6 位數字完成綁定。"
      onClose={onClose}
      footer={
        <>
          <button type="button" className="btn" onClick={onClose}>取消</button>
          <SubmitButton loading={busy} form="tfa-form" loadingText="驗證中…">啟用 2FA</SubmitButton>
        </>
      }
    >
      {!data ? (
        <p className="text-muted" role="status">正在產生密鑰…</p>
      ) : (
        <div className="stack">
          {error && <Alert tone="error">{error}</Alert>}
          <div className="tfa-qr" role="img" aria-label="兩步驟驗證 QR Code，請以驗證器 App 掃描">
            <QRCodeSVG
              value={data.otpauth_uri}
              size={180}
              level="M"
              marginSize={2}
              fgColor="#101828"
              bgColor="#ffffff"
            />
          </div>
          <div className="field">
            <span className="field__label">手動輸入密鑰</span>
            <div className="secret-block">{data.secret}</div>
            <p className="field__hint">掃描失敗時，可在驗證器 App 中手動輸入此密鑰。</p>
          </div>
          <form id="tfa-form" onSubmit={submit}>
            <Field
              label="驗證碼"
              value={code}
              onChange={(e) => setCode(e.target.value.replace(/\D/g, '').slice(0, 6))}
              inputMode="numeric"
              autoComplete="one-time-code"
              placeholder="000000"
              hint="輸入驗證器 App 目前顯示的 6 位數字。"
              mono
              required
            />
          </form>
        </div>
      )}
    </Modal>
  );
}

interface BackupCodesDialogProps {
  user: User;
  codes: string[];
  onClose: () => void;
}

/** 備用碼僅顯示一次，明確警告並提供複製。 */
export function BackupCodesDialog({ user, codes, onClose }: BackupCodesDialogProps) {
  const [copied, setCopied] = useState(false);

  return (
    <Modal
      title={`2FA 備用碼 — ${user.name}`}
      onClose={onClose}
      footer={
        <>
          <button
            type="button"
            className="btn btn--primary"
            onClick={() => { navigator.clipboard.writeText(codes.join('\n')); setCopied(true); }}
          >
            <Icon name="copy" size={16} />{copied ? '已複製' : '複製全部'}
          </button>
          <button type="button" className="btn" onClick={onClose}>關閉</button>
        </>
      }
    >
      <Alert tone="warning">
        這些備用碼只會顯示這一次，關閉後無法再取得。每個備用碼僅能使用一次，供無法使用驗證器 App 時登入。
      </Alert>
      <div className="secret-block">
        {codes.map((c) => <div key={c}>{c}</div>)}
      </div>
    </Modal>
  );
}

interface WhitelistDialogProps {
  user: User;
  onSave: (value: string) => Promise<void>;
  onClose: () => void;
}

/** IP 白名單編輯（取代原本的瀏覽器 prompt，提供說明與可讀的輸入框）。 */
export function WhitelistDialog({ user, onSave, onClose }: WhitelistDialogProps) {
  const [value, setValue] = useState(user.ip_whitelist || '');
  const [busy, setBusy] = useState(false);

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    setBusy(true);
    try {
      await onSave(value.trim());
    } finally {
      setBusy(false);
    }
  }

  return (
    <Modal
      title={`IP 白名單 — ${user.name}`}
      description="設定後，此使用者僅能從名單內的位址登入。"
      onClose={onClose}
      footer={
        <>
          <button type="button" className="btn" onClick={onClose}>取消</button>
          <SubmitButton loading={busy} form="wl-form" loadingText="儲存中…">儲存</SubmitButton>
        </>
      }
    >
      <form id="wl-form" onSubmit={submit}>
        <Field
          label="允許的 IP 或網段"
          value={value}
          onChange={(e) => setValue(e.target.value)}
          placeholder="203.0.113.5, 10.0.0.0/8"
          hint="以逗號分隔 IP 或 CIDR 網段；留空表示不限制來源位址。"
          mono
        />
      </form>
    </Modal>
  );
}

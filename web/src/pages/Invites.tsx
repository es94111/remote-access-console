import { useCallback, useEffect, useState } from 'react';
import { api, Invite } from '../api';
import Icon from '../components/Icon';
import { Alert, AsyncSection, EmptyState } from '../components/Feedback';
import { CheckField, Field, SubmitButton } from '../components/Form';
import { Card, PageHeader, StatusBadge } from '../components/Page';
import { formatDateTime, useTimezone } from '../timezone';

export default function Invites() {
  const timezone = useTimezone();
  const [invites, setInvites] = useState<Invite[]>([]);
  const [error, setError] = useState('');
  const [actionError, setActionError] = useState('');
  const [ok, setOk] = useState('');
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [name, setName] = useState('');
  const [email, setEmail] = useState('');
  const [isAdmin, setIsAdmin] = useState(false);
  const [lastLink, setLastLink] = useState('');
  const [sending, setSending] = useState('');

  const load = useCallback(async () => {
    setLoading(true);
    setError('');
    try {
      setInvites(await api.listInvites());
    } catch (err) {
      setError(err instanceof Error ? err.message : '無法取得邀請清單');
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => { load(); }, [load]);

  async function create(e: React.FormEvent) {
    e.preventDefault();
    setActionError('');
    setOk('');
    setSaving(true);
    try {
      const resp = await api.createInvite({ name, email, is_admin: isAdmin });
      setLastLink(`${window.location.origin}${resp.link}`);
      setOk(`邀請已建立：${resp.name}`);
      setName(''); setEmail(''); setIsAdmin(false);
      await load();
    } catch (err) {
      setActionError(err instanceof Error ? err.message : '建立邀請失敗');
    } finally {
      setSaving(false);
    }
  }

  async function revoke(inv: Invite) {
    if (!confirm(`確定撤銷「${inv.name}」的邀請？既有連結將立即失效。`)) return;
    setActionError('');
    try {
      await api.revokeInvite(inv.token);
      await load();
    } catch (err) {
      setActionError(err instanceof Error ? err.message : '撤銷邀請失敗');
    }
  }

  async function copyLink(token: string) {
    const url = `${window.location.origin}/register?token=${token}`;
    try {
      await navigator.clipboard.writeText(url);
      setOk('邀請連結已複製到剪貼簿');
    } catch {
      setLastLink(url);
      setOk('瀏覽器不允許自動複製，連結已顯示於下方供手動複製');
    }
  }

  async function send(invite: Invite) {
    setActionError('');
    setOk('');
    setSending(invite.token);
    try {
      await api.sendInvite(invite.token);
      setOk(`邀請已寄到 ${invite.email}`);
    } catch (err) {
      setActionError(err instanceof Error ? err.message : '寄送邀請失敗');
    } finally {
      setSending('');
      await load();
    }
  }

  return (
    <>
      <PageHeader
        title="使用者邀請"
        description="建立一次性註冊連結，受邀者可自行設定密碼完成註冊。"
      />

      {actionError && <Alert tone="error">{actionError}</Alert>}
      {ok && <Alert tone="success">{ok}</Alert>}

      <div className="stack">
        <Card title="建立邀請">
          <form className="stack" onSubmit={create} style={{ maxWidth: 520 }}>
            <Field
              label="名稱"
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder="受邀者名稱"
              hint="將成為註冊後的預設帳號名稱。"
              required
            />
            <Field
              label="Email"
              type="email"
              inputMode="email"
              autoComplete="email"
              value={email}
              onChange={(e) => setEmail(e.target.value)}
              placeholder="name@example.com"
              hint="選填。設定寄信服務後可寄送邀請連結。"
            />
            <CheckField
              label="授予管理員權限"
              hint="管理員可存取所有主控台功能，請謹慎授予。"
              checked={isAdmin}
              onChange={(e) => setIsAdmin(e.target.checked)}
            />
            <div className="form-actions">
              <SubmitButton loading={saving} loadingText="建立中…">建立邀請</SubmitButton>
            </div>
          </form>
        </Card>

        {lastLink && (
          <Card title="邀請連結" description="請將一次性的註冊連結交給受邀者。">
            <div className="secret-block">{lastLink}</div>
            <div className="form-actions">
              <button
                type="button"
                className="btn"
                onClick={() => { navigator.clipboard.writeText(lastLink); setOk('邀請連結已複製到剪貼簿'); }}
              >
                <Icon name="copy" size={16} />複製連結
              </button>
            </div>
          </Card>
        )}

        <Card title="邀請紀錄" flush>
          <AsyncSection
            loading={loading}
            error={error}
            isEmpty={invites.length === 0}
            onRetry={load}
            empty={
              <EmptyState
                icon="mail"
                title="尚未建立任何邀請"
                description="使用上方表單建立邀請後，可把連結傳給對方完成註冊。"
              />
            }
          >
            <div className="table-wrap">
              <table className="table">
                <caption className="sr-only">已建立的使用者邀請</caption>
                <thead>
                  <tr>
                    <th scope="col">名稱</th>
                    <th scope="col">Email</th>
                    <th scope="col">權限</th>
                    <th scope="col">到期時間</th>
                    <th scope="col">狀態</th>
                    <th scope="col" className="table__actions">操作</th>
                  </tr>
                </thead>
                <tbody>
                  {invites.map((inv) => (
                    <tr key={inv.token}>
                      <td>{inv.name}</td>
                      <td>{inv.email || '—'}</td>
                      <td>
                        <StatusBadge tone={inv.is_admin ? 'warning' : 'neutral'} dot={false}>
                          {inv.is_admin ? '管理員' : '一般使用者'}
                        </StatusBadge>
                      </td>
                      <td className="table__time">{formatDateTime(inv.expires_at, timezone)}</td>
                      <td>
                        <StatusBadge tone={inv.used ? 'neutral' : 'success'}>
                          {inv.used ? '已使用' : '待使用'}
                        </StatusBadge>
                        {inv.mail_state === 'sent' && <span className="text-muted text-sm">已寄出</span>}
                        {inv.mail_state === 'failed' && <span className="text-muted text-sm">寄送失敗</span>}
                      </td>
                      <td className="table__actions">
                        {inv.used ? (
                          <span className="text-muted text-sm">—</span>
                        ) : (
                          <span className="btn-group">
                            {inv.email && <button type="button" className="btn btn--sm" disabled={!!sending} onClick={() => send(inv)}>
                              <Icon name="mail" size={14} />{sending === inv.token ? '寄送中…' : inv.mail_state === 'unsent' ? '寄出邀請' : '重新寄送'}
                            </button>}
                            <button type="button" className="btn btn--sm" onClick={() => copyLink(inv.token)}>
                              <Icon name="link" size={14} />複製連結
                            </button>
                            <button type="button" className="btn btn--sm btn--danger" onClick={() => revoke(inv)}>
                              <Icon name="trash" size={14} />撤銷
                            </button>
                          </span>
                        )}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </AsyncSection>
        </Card>
      </div>
    </>
  );
}

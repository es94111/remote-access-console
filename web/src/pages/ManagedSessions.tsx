import { useEffect, useRef, useState, type FormEvent } from 'react';
import { api, getIsAdmin, getPerms, type ManagedSession } from '../api';
import { Alert, AsyncSection } from '../components/Feedback';
import { CheckField, Field } from '../components/Form';
import { Card, PageHeader, StatusBadge } from '../components/Page';
import { useDeploymentMode } from '../context/DeploymentModeContext';
import { modeCopy } from '../deploymentMode';
import { formatDateTime, useTimezone } from '../timezone';

const STATES: Record<string, string> = {
  active: '進行中', disconnecting: '等待中斷確認', disconnected: '已中斷',
  timeout: '中斷確認逾時', ended: '已結束', offline: '受控端未回報',
};

export default function ManagedSessions() {
  const mode = useDeploymentMode();
  const timezone = useTimezone();
  const [items, setItems] = useState<ManagedSession[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');
  const [hasLoaded, setHasLoaded] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const listRegion = useRef<HTMLDivElement>(null);
  const [actionError, setActionError] = useState('');
  const [device, setDevice] = useState('');
  const [guest, setGuest] = useState(false);
  const [deviceUuid, setDeviceUuid] = useState('');
  const [deviceKey, setDeviceKey] = useState('');
  const [ticket, setTicket] = useState('');
  const [ticketBound, setTicketBound] = useState(false);
  const [busy, setBusy] = useState('');
  const admin = getIsAdmin();
  const perms = getPerms();
  const canList = mode === 'managed' && (admin || perms.includes('logs:view'));
  const canEnroll = admin || perms.includes('devices:enroll');
  const canDisconnect = admin || perms.includes('sessions:disconnect');

  useEffect(() => {
    if (!canList) return;
    setLoading(true);
    setError('');
    setHasLoaded(false);
    let active = true;
    let initialized = false;
    let timer: number | undefined;
    async function poll() {
      try {
        const sessions = await api.listManagedSessions();
        if (active) {
          initialized = true;
          setHasLoaded(true);
          setItems(sessions);
          setError('');
        }
      } catch (err) {
        if (active) setError(err instanceof Error ? err.message : '無法取得工作階段');
      } finally {
        if (active) {
          setLoading(false);
          if (initialized) timer = window.setTimeout(poll, 3000);
        }
      }
    }
    void poll();
    return () => { active = false; window.clearTimeout(timer); };
  }, [canList, attempt]);

  async function enroll(event: FormEvent) {
    event.preventDefault();
    if (busy) return;
    setActionError('');
    setTicket('');
    setBusy('enroll');
    try {
      const reply = await api.issueEnrollment(device.trim(), guest, {
        ...(deviceUuid.trim() ? { device_uuid: deviceUuid.trim() } : {}),
        ...(deviceKey.trim() ? { public_key: deviceKey.trim() } : {}),
      });
      setTicket(reply.token);
      setTicketBound(reply.bound);
    } catch (err) {
      setActionError(err instanceof Error ? err.message : '無法核發部署票證');
    } finally {
      setBusy('');
    }
  }

  async function disconnect(item: ManagedSession) {
    if (!window.confirm('確定中斷這個遠端工作階段？')) return;
    setBusy(item.id);
    setActionError('');
    try {
      await api.disconnectManagedSession(item.id);
      setItems((rows) => rows.map((row) => row.id === item.id ? { ...row, state: 'disconnecting' } : row));
    } catch (err) {
      setActionError(err instanceof Error ? err.message : '無法中斷連線');
    } finally {
      setBusy('');
    }
  }

  return <>
    <PageHeader title="活動連線" description={modeCopy[mode].sessions} />
    {mode === 'managed' && actionError && <Alert tone="error">{actionError}</Alert>}
    <div className="stack">
      {canEnroll && mode === 'managed' && <Card title="受控設備部署">
        <form className="stack" onSubmit={enroll}>
          <Field label="RustDesk 設備 ID" value={device} required maxLength={64} onChange={(event) => setDevice(event.target.value)} />
          <Field label="裝置 UUID（選填）" value={deviceUuid} maxLength={128} onChange={(event) => setDeviceUuid(event.target.value)} hint="重新部署已知裝置時可留空，後端會自動綁定已登記的裝置；全新設備請由管理員核發，或填入裝置 UUID／公鑰綁定。" />
          <Field label="裝置 Ed25519 公鑰 base64（選填）" value={deviceKey} onChange={(event) => setDeviceKey(event.target.value)} hint="與裝置 UUID 二選一即可；留空時以後端自動綁定或管理員首次部署為準。" />
          <CheckField label="允許未登入的操作者連線" checked={guest} onChange={(event) => setGuest(event.target.checked)} />
          <button type="submit" className="btn btn--primary" disabled={!!busy || !device.trim()}>核發一次性票證</button>
        </form>
        {ticket && <div className="stack">
          <p>票證有效 10 分鐘。{ticketBound ? '此票證已綁定該裝置，他台裝置無法使用。' : '此票證未綁定裝置（管理員首次部署），請儘快使用。'}在受控設備執行以下指令完成登記。</p>
          <code>rustdesk --deploy --token {ticket}</code>
        </div>}
      </Card>}
      {canList && <Card title="工作階段" flush>
        <div className="managed-session-list" ref={listRegion} tabIndex={-1} role="group" aria-label="工作階段列表">
        {hasLoaded && error && <Alert tone="warning">{error}。系統會自動重試；目前顯示上次查詢結果。</Alert>}
        <AsyncSection loading={loading} error={hasLoaded ? '' : error} isEmpty={items.length === 0}
          empty={<p>{error ? '上次查詢未發現受控端回報的工作階段。' : '目前沒有受控端回報的工作階段。'}</p>}
          onRetry={() => {
            listRegion.current?.focus();
            setAttempt((value) => value + 1);
          }}>
          <div className="table-wrap"><table className="table">
            <thead><tr>
              <th scope="col">受控設備</th><th scope="col">操作者</th><th scope="col">來源 IP</th>
              <th scope="col">連線方式</th><th scope="col">開始時間</th><th scope="col">狀態</th><th scope="col">操作</th>
            </tr></thead>
            <tbody>{items.map((item) => <tr key={item.id}>
              <td>{item.target_name}（{item.target_device}）</td><td>{item.controller_name ?? '訪客'}</td>
              <td>{item.source_ip}</td><td>{item.transport === 'relay' ? '中繼' : item.transport === 'p2p' ? 'P2P' : '—'}{item.controller_via === 'websocket' ? '（Web）' : ''}</td>
              <td>{formatDateTime(item.created_at, timezone)}</td>
              <td><StatusBadge tone={item.state === 'active' ? 'success' : 'neutral'}>{STATES[item.state] ?? item.state}</StatusBadge></td>
              <td>{mode === 'managed' && canDisconnect && ['active', 'offline', 'timeout'].includes(item.state) &&
                <button type="button" className="btn btn--sm btn--danger" onClick={() => disconnect(item)} disabled={!!busy}>中斷</button>}</td>
            </tr>)}</tbody>
          </table></div>
        </AsyncSection>
        </div>
      </Card>}
    </div>
  </>;
}

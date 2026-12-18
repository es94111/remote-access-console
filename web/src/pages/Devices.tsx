import { useCallback, useEffect, useState } from 'react';
import { api, Device, DeviceGroup, DeviceHistoryEntry } from '../api';
import Icon from '../components/Icon';
import { Alert, AsyncSection, EmptyState } from '../components/Feedback';
import { SelectField } from '../components/Form';
import { Card, PageHeader, StatusBadge } from '../components/Page';
import Modal from '../components/Modal';
import { useDeploymentMode } from '../context/DeploymentModeContext';
import { formatDateTime, useTimezone } from '../timezone';

const KIND_LABEL: Record<string, string> = {
  conn: '連線', file: '檔案', alarm: '警報', console: '主控台',
};

// 與後端總覽頁一致：最近 5 分鐘有心跳的設備視為線上。
const ONLINE_WINDOW_MS = 5 * 60 * 1000;
const SERVER_UTC_RE = /^\d{4}-\d{2}-\d{2}[ T]\d{2}:\d{2}:\d{2}(?:\.\d+)?$/;

function isDeviceOnline(lastOnline: string | null, now: number): boolean {
  if (!lastOnline) return false;
  const value = SERVER_UTC_RE.test(lastOnline)
    ? `${lastOnline.replace(' ', 'T')}Z`
    : lastOnline;
  const elapsed = now - Date.parse(value);
  return !Number.isNaN(elapsed) && elapsed <= ONLINE_WINDOW_MS;
}

export default function Devices() {
  const mode = useDeploymentMode();
  const [devices, setDevices] = useState<Device[]>([]);
  const [deviceGroups, setDeviceGroups] = useState<DeviceGroup[]>([]);
  const [error, setError] = useState('');
  const [actionError, setActionError] = useState('');
  const [loading, setLoading] = useState(true);
  const [historyDevice, setHistoryDevice] = useState<Device | null>(null);
  const [history, setHistory] = useState<DeviceHistoryEntry[]>([]);
  const [historyLoading, setHistoryLoading] = useState(false);
  const [historyError, setHistoryError] = useState('');
  const [search, setSearch] = useState('');
  const [now, setNow] = useState(() => Date.now());
  const timezone = useTimezone();

  const load = useCallback(async (q?: string) => {
    setLoading(true);
    setError('');
    try {
      const [resp, groups] = await Promise.all([
        api.listDevices(q),
        api.listDeviceGroups(),
      ]);
      setDevices(resp.devices);
      setDeviceGroups(groups);
    } catch (err) {
      setError(err instanceof Error ? err.message : '無法取得設備清單');
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => { load(); }, [load]);

  // 讓線上標示在頁面停留時也能隨 5 分鐘門檻更新。
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 30_000);
    return () => window.clearInterval(timer);
  }, []);

  async function run(fn: () => Promise<unknown>, fallback: string) {
    setActionError('');
    try {
      await fn();
      await load(search);
    } catch (err) {
      setActionError(err instanceof Error ? err.message : fallback);
    }
  }

  async function openHistory(d: Device) {
    setHistoryDevice(d);
    setHistory([]);
    setHistoryError('');
    setHistoryLoading(true);
    try {
      const resp = await api.deviceHistory(d.guid, 200, 0);
      setHistory(resp.logs);
    } catch (err) {
      setHistoryError(err instanceof Error ? err.message : '無法取得設備歷史');
    } finally {
      setHistoryLoading(false);
    }
  }

  const toggleStatus = (d: Device) =>
    run(() => api.setDeviceStatus(d.guid, d.status === 0 ? 'enable' : 'disable'), '變更設備狀態失敗');

  function remove(d: Device) {
    if (!confirm(`確定刪除設備「${d.name || d.guid}」？此操作無法復原。`)) return;
    run(() => api.deleteDevice(d.guid), '刪除設備失敗');
  }

  const assignGroup = (d: Device, groupGuid: string) =>
    run(() => api.assignDeviceGroup(d.guid, groupGuid), '指派設備群組失敗');

  const onlineCount = devices.filter((d) => isDeviceOnline(d.last_online, now)).length;
  const enabledCount = devices.filter((d) => d.status !== 0).length;

  return (
    <>
      <PageHeader
        title="設備管理"
        description={mode === 'lite'
          ? '一般模式下，停用會更新設備狀態，並將設備從用戶端可存取清單移除，但不會中斷或阻擋透過開源核心的連線。'
          : '檢視已註冊的設備、指派設備群組，或停用不再使用的設備。'}
        actions={
          <button type="button" className="btn" onClick={() => load(search)} disabled={loading}>
            <Icon name="refresh" size={16} />重新整理
          </button>
        }
      />

      {actionError && <Alert tone="error">{actionError}</Alert>}

      <Card
        title="設備清單"
        description={loading ? undefined : `共 ${devices.length} 台，其中 ${onlineCount} 台在線上、${enabledCount} 台為啟用狀態`}
        flush
      >
        <div className="card__toolbar">
          <form
            className="search-form"
            onSubmit={(e) => { e.preventDefault(); load(search); }}
          >
            <input
              className="input"
              type="search"
              placeholder="搜尋設備名稱或 ID（支援 % 萬用字元）"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              aria-label="搜尋設備"
            />
            <button type="submit" className="btn btn--sm">查詢</button>
            {search && (
              <button type="button" className="btn btn--sm" onClick={() => { setSearch(''); load(''); }}>
                清除
              </button>
            )}
          </form>
        </div>
        <AsyncSection
          loading={loading}
          error={error}
          isEmpty={devices.length === 0}
          onRetry={load}
          empty={
            <EmptyState
              icon="monitor"
              title="尚未有設備註冊"
              description="使用者以 RustDesk 用戶端登入並連線後，設備會自動出現在這份清單。"
            />
          }
        >
          <div className="table-wrap">
            <table className="table">
              <caption className="sr-only">已註冊設備列表</caption>
              <thead>
                <tr>
                  <th scope="col">設備 ID</th>
                  <th scope="col">名稱</th>
                  <th scope="col">作業系統</th>
                  <th scope="col">平台</th>
                  <th scope="col">群組</th>
                  <th scope="col">最後上線</th>
                  <th scope="col">連線</th>
                  <th scope="col">狀態</th>
                  <th scope="col" className="table__actions">操作</th>
                </tr>
              </thead>
              <tbody>
                {devices.map((d) => (
                  <tr key={d.guid}>
                    <td className="table__id">{d.guid}</td>
                    <td>{d.name || <span className="text-muted">未命名</span>}</td>
                    <td>{d.os || d.platform || '—'}</td>
                    <td>{d.platform || '—'}</td>
                    <td>
                      <SelectField
                        label={`${d.name || d.guid} 的設備群組`}
                        compact
                        value={d.device_group_name ?? ''}
                        onChange={(e) => {
                          const g = deviceGroups.find((x) => x.name === e.target.value);
                          assignGroup(d, g ? g.guid : '');
                        }}
                      >
                        <option value="">未分組</option>
                        {deviceGroups.map((g) => (
                          <option key={g.guid} value={g.name}>{g.name}</option>
                        ))}
                      </SelectField>
                    </td>
                    <td className="table__time">
                      {d.last_online ? formatDateTime(d.last_online, timezone) : '從未上線'}
                    </td>
                    <td>
                      <StatusBadge tone={isDeviceOnline(d.last_online, now) ? 'success' : 'neutral'}>
                        {isDeviceOnline(d.last_online, now) ? '線上' : '離線'}
                      </StatusBadge>
                    </td>
                    <td>
                      <StatusBadge tone={d.status === 0 ? 'danger' : 'success'}>
                        {d.status === 0 ? '已停用' : '啟用中'}
                      </StatusBadge>
                      {mode === 'managed' && d.managed && <div className="text-muted text-sm">
                        {d.managed_strategy_applied ? '策略已確認' : '等待受控端確認策略'}
                      </div>}
                    </td>
                    <td className="table__actions">
                      <span className="btn-group">
                        <button type="button" className="btn btn--sm" onClick={() => toggleStatus(d)}>
                          <Icon name="power" size={14} />
                          {d.status === 0 ? '啟用' : '停用'}
                        </button>
                        <button type="button" className="btn btn--sm" onClick={() => openHistory(d)}>
                          <Icon name="logs" size={14} />歷史
                        </button>
                        <button type="button" className="btn btn--sm btn--danger" onClick={() => remove(d)}>
                          <Icon name="trash" size={14} />刪除
                        </button>
                      </span>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </AsyncSection>
      </Card>

      {historyDevice && (
        <Modal
          title={`${historyDevice.name || historyDevice.guid} 的連線歷史`}
          description="該設備的審計紀錄時間軸（連線、檔案、警報），依時間倒序。"
          size="lg"
          onClose={() => setHistoryDevice(null)}
        >
          {historyError && <Alert tone="error">{historyError}</Alert>}
          {historyLoading ? (
            <p className="text-muted">載入中…</p>
          ) : history.length === 0 ? (
            <p className="text-muted">此設備尚無審計紀錄。</p>
          ) : (
            <div className="table-wrap">
              <table className="table">
                <caption className="sr-only">設備連線歷史</caption>
                <thead>
                  <tr>
                    <th scope="col">時間</th>
                    <th scope="col">類型</th>
                    <th scope="col">動作</th>
                    <th scope="col">詳情</th>
                    <th scope="col">備註</th>
                  </tr>
                </thead>
                <tbody>
                  {history.map((log) => (
                    <tr key={log.id}>
                      <td className="table__time">{formatDateTime(log.created_at, timezone)}</td>
                      <td><StatusBadge tone={log.kind === 'alarm' ? 'danger' : log.kind === 'file' ? 'warning' : 'success'}>{KIND_LABEL[log.kind] ?? log.kind}</StatusBadge></td>
                      <td className="table__truncate" style={{ maxWidth: 140 }}>{log.action}</td>
                      <td className="table__truncate" style={{ maxWidth: 260 }}>{log.detail || '—'}</td>
                      <td>{log.note || '—'}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </Modal>
      )}
    </>
  );
}

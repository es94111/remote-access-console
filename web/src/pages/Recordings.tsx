import { useEffect, useState, type FormEvent } from 'react';
import { api, getIsAdmin, getPerms, getToken, type Recording, type RecordingSettings } from '../api';
import { Alert } from '../components/Feedback';
import { CheckField, Field, SubmitButton } from '../components/Form';
import Icon from '../components/Icon';
import { Card, PageHeader } from '../components/Page';
import { formatDateTime, useTimezone } from '../timezone';

const MIB = 1024 * 1024;
const GIB = 1024 * MIB;

function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < MIB) return `${(bytes / 1024).toFixed(1)} KiB`;
  if (bytes < GIB) return `${(bytes / MIB).toFixed(1)} MiB`;
  return `${(bytes / GIB).toFixed(2)} GiB`;
}

const DIRECTION: Record<string, string> = {
  incoming: '連入',
  outgoing: '連出',
  unknown: '—',
};

export default function Recordings() {
  const [recordings, setRecordings] = useState<Recording[]>([]);
  const [total, setTotal] = useState(0);
  const [settings, setSettings] = useState<RecordingSettings | null>(null);
  const [form, setForm] = useState({ enabled: false, retention_days: 30, max_file_gib: 2, quota_gib: 10 });
  const [playing, setPlaying] = useState<{ id: string; url: string } | null>(null);
  const [busy, setBusy] = useState('');
  const [error, setError] = useState('');
  const [notice, setNotice] = useState('');
  const [refresh, setRefresh] = useState(0);
  const timezone = useTimezone();
  const canManage = getIsAdmin() || getPerms().includes('recordings:manage');
  const canDelete = getIsAdmin() || getPerms().includes('recordings:delete');

  // 權限不足（403）時給明確提示，而非只顯示後端原訊息（見 C-09）。
  function permissionAwareError(err: unknown, fallback: string, action: string): string {
    const msg = err instanceof Error ? err.message : fallback;
    return /403|Forbidden/.test(msg)
      ? `權限不足（HTTP 403）：您沒有${action}的權限，請聯絡管理員。`
      : msg;
  }

  // 錄影內容改以 Authorization 取 blob，不再把簽章 token 放進網址
  // （見 C-08；模式抄 Audits.tsx / ClientBuilds.tsx 的 blob 下載）。
  // 後端 content 端點優先接受 Authorization，簽章 token 只作 <video>
  // 無法帶標頭時的備援，故此處不再呼叫 recordingPlaybackUrl。
  async function fetchRecordingBlob(recording: Recording, download: boolean): Promise<Blob> {
    const token = getToken();
    const res = await fetch(
      `/api/admin/recordings/${encodeURIComponent(recording.id)}/content${download ? '?download=1' : ''}`,
      { headers: token ? { Authorization: `Bearer ${token}` } : {} },
    );
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    return res.blob();
  }

  // 播放用的 blob URL 隨 playing 變化／卸載時釋放，避免記憶體殘留。
  useEffect(() => () => {
    if (playing) URL.revokeObjectURL(playing.url);
  }, [playing]);

  useEffect(() => {
    let current = true;
    async function load() {
      try {
        const [list, cfg] = await Promise.all([api.listRecordings(), api.getRecordingSettings()]);
        if (!current) return;
        setRecordings(list.recordings);
        setTotal(list.total);
        setSettings(cfg);
        setForm({
          enabled: cfg.enabled,
          retention_days: cfg.retention_days,
          max_file_gib: Math.round((cfg.max_file_bytes / GIB) * 100) / 100,
          quota_gib: Math.round((cfg.quota_bytes / GIB) * 100) / 100,
        });
      } catch (err) {
        if (current) setError(permissionAwareError(err, '無法載入錄影', '查看錄影'));
      }
    }
    void load();
    return () => { current = false; };
  }, [refresh]);

  async function saveSettings(event: FormEvent) {
    event.preventDefault();
    setBusy('settings');
    setError('');
    setNotice('');
    try {
      const saved = await api.setRecordingSettings({
        enabled: form.enabled,
        retention_days: Math.trunc(form.retention_days),
        max_file_bytes: Math.round(form.max_file_gib * GIB),
        quota_bytes: Math.round(form.quota_gib * GIB),
      });
      setSettings(saved);
      setNotice(saved.enabled ? '錄影儲存已啟用。' : '錄影儲存已停用（既有錄影仍可查詢）。');
      setRefresh((value) => value + 1);
    } catch (err) {
      setError(err instanceof Error ? err.message : '無法儲存錄影設定');
    } finally {
      setBusy('');
    }
  }

  async function play(recording: Recording) {
    setBusy(recording.id);
    setError('');
    try {
      const blob = await fetchRecordingBlob(recording, false);
      setPlaying({ id: recording.id, url: URL.createObjectURL(blob) });
    } catch (err) {
      setError(permissionAwareError(err, '無法播放錄影', '播放錄影'));
    } finally {
      setBusy('');
    }
  }

  async function download(recording: Recording) {
    setBusy(recording.id);
    setError('');
    try {
      const blob = await fetchRecordingBlob(recording, true);
      const url = URL.createObjectURL(blob);
      const anchor = document.createElement('a');
      anchor.href = url;
      anchor.download = `recording-${recording.id}.${recording.format}`;
      anchor.click();
      window.setTimeout(() => URL.revokeObjectURL(url), 1000);
    } catch (err) {
      setError(permissionAwareError(err, '無法下載錄影', '下載錄影'));
    } finally {
      setBusy('');
    }
  }

  async function remove(recording: Recording) {
    if (!window.confirm(`確定刪除這支錄影（${formatSize(recording.size_bytes)}）？刪除後無法復原。`)) return;
    setBusy(recording.id);
    setError('');
    try {
      await api.deleteRecording(recording.id);
      if (playing?.id === recording.id) setPlaying(null);
      setRefresh((value) => value + 1);
    } catch (err) {
      setError(err instanceof Error ? err.message : '無法刪除錄影');
    } finally {
      setBusy('');
    }
  }

  return <>
    <PageHeader
      title="工作階段錄影"
      description="用戶端上傳的錄影集中儲存於伺服器；僅具錄影權限且位於角色範圍內的使用者可查詢、播放與下載，存取皆寫入審計日誌。"
    />
    <div className="stack">
      {error && <Alert tone="error">{error}</Alert>}
      {notice && <Alert tone="success">{notice}</Alert>}
      {settings && !settings.enabled && (
        <Alert tone="warning">錄影儲存尚未啟用，用戶端上傳會被拒絕。{canManage ? '可在下方啟用。' : '請聯絡管理員啟用。'}</Alert>
      )}
      {settings && (
        <Card title="儲存狀態">
          <p>
            共 {settings.recording_count} 支錄影，使用 {formatSize(settings.usage_bytes)}／
            上限 {formatSize(settings.quota_bytes)}；保存期限{' '}
            {settings.retention_days === 0 ? '不自動刪除' : `${settings.retention_days} 天（逾期每小時自動清理）`}；
            單檔上限 {formatSize(settings.max_file_bytes)}。
          </p>
        </Card>
      )}
      {canManage && settings && (
        <Card title="錄影設定">
          <form className="stack" onSubmit={saveSettings}>
            <CheckField
              label="啟用錄影儲存（接受用戶端上傳）"
              checked={form.enabled}
              onChange={(event) => setForm({ ...form, enabled: event.target.checked })}
            />
            <Field
              label="保存天數（0 = 不自動刪除）"
              type="number"
              min={0}
              max={3650}
              value={form.retention_days}
              onChange={(event) => setForm({ ...form, retention_days: Number(event.target.value) })}
            />
            <Field
              label="單檔上限（GiB）"
              type="number"
              min={0.01}
              max={16}
              step={0.01}
              value={form.max_file_gib}
              onChange={(event) => setForm({ ...form, max_file_gib: Number(event.target.value) })}
            />
            <Field
              label="總容量上限（GiB）"
              type="number"
              min={0.01}
              max={1024}
              step={0.01}
              value={form.quota_gib}
              onChange={(event) => setForm({ ...form, quota_gib: Number(event.target.value) })}
            />
            <div className="form-actions">
              <SubmitButton loading={busy === 'settings'}>儲存設定</SubmitButton>
            </div>
          </form>
        </Card>
      )}
      {playing && (
        <Card title="播放錄影" actions={<button className="btn btn--sm" type="button" onClick={() => setPlaying(null)}>關閉</button>}>
          {/* 播放改以 Authorization 取 blob 餵給 <video>，簽章 token 不再出現在網址；關閉播放器即釋放 blob URL。整檔先載入記憶體，大檔播放時需等待下載完成。 */}
          <video controls autoPlay src={playing.url} style={{ width: '100%', maxHeight: '70vh', background: '#000' }} />
        </Card>
      )}
      <Card title={`錄影清單（${total}）`} actions={<button className="btn btn--sm" type="button" onClick={() => { setError(''); setRefresh((value) => value + 1); }}>
        <Icon name="refresh" size={14} />重新整理
      </button>}>
        {recordings.length === 0 ? <p className="text-muted">{settings === null && !error ? '載入中…' : '目前沒有錄影。'}</p> :
          <div className="table-wrap">
            <table className="table">
              <caption className="sr-only">工作階段錄影清單</caption>
              <thead><tr>
                <th scope="col">上傳時間</th><th scope="col">上傳者</th><th scope="col">設備</th>
                <th scope="col">對端</th><th scope="col">方向</th><th scope="col">檔名</th>
                <th scope="col">大小</th><th scope="col" className="table__actions">操作</th>
              </tr></thead>
              <tbody>{recordings.map((recording) => <tr key={recording.id}>
                <td>{formatDateTime(recording.created_at, timezone)}</td>
                <td>{recording.uploader_name ?? '—'}</td>
                <td>{recording.device_name || recording.device_guid || '—'}</td>
                <td>{recording.peer_id ?? '—'}{recording.peer_id && !recording.peer_verified ? '（未驗證）' : ''}</td>
                <td>{DIRECTION[recording.direction] ?? recording.direction}{!recording.direction_verified ? '（未驗證）' : ''}</td>
                <td>{recording.original_name}</td>
                <td>{formatSize(recording.size_bytes)}</td>
                <td className="table__actions">
                  <button type="button" className="btn btn--sm" disabled={!!busy} onClick={() => void play(recording)}>播放</button>{' '}
                  <button type="button" className="btn btn--sm" disabled={!!busy} onClick={() => void download(recording)}>
                    <Icon name="download" size={14} />下載
                  </button>{' '}
                  {canDelete && <button type="button" className="btn btn--sm" disabled={!!busy} onClick={() => void remove(recording)}>刪除</button>}
                </td>
              </tr>)}</tbody>
            </table>
          </div>}
      </Card>
    </div>
  </>;
}

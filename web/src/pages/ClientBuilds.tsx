import { useEffect, useRef, useState, type FormEvent } from 'react';
import { api, type ClientBuild, type ClientBuildPlatform, type ClientBuildPreview } from '../api';
import { Alert, AsyncSection } from '../components/Feedback';
import { Field, SelectField, SubmitButton } from '../components/Form';
import Icon from '../components/Icon';
import { Card, PageHeader, StatusBadge } from '../components/Page';
import { formatDateTime, useTimezone } from '../timezone';

const PLATFORM_NAMES: Record<ClientBuildPlatform, string> = {
  'windows-x64': 'Windows x64 MSI',
  'macos-arm64': 'macOS Apple Silicon DMG',
};

const STATUS = {
  queued: { label: '排隊中', tone: 'neutral' },
  building: { label: '建置中', tone: 'info' },
  ready: { label: '可下載', tone: 'success' },
  failed: { label: '失敗', tone: 'danger' },
  cancelled: { label: '已取消', tone: 'neutral' },
  expired: { label: '已過期', tone: 'neutral' },
} as const;

const STAGES: Record<string, string> = {
  preparing: '準備原始碼與品牌',
  building: '編譯中',
  signing: '簽署中',
  packaging: '打包安裝包',
  uploading: '上傳安裝包',
  done: '完成',
};

const FAILURES: Record<string, string> = {
  expired: '工作逾時（工作站未在期限內完成）',
  worker_failed: '工作站建置失敗',
  minimum_macos_changed: 'macOS 最低版本已變更，請重新建置安裝檔',
  platform_retired: '平台已停用',
};

function formatSize(bytes: number | null): string {
  if (bytes === null) return '—';
  if (bytes >= 1024 ** 3) return `${(bytes / 1024 ** 3).toFixed(2)} GiB`;
  if (bytes >= 1024 ** 2) return `${(bytes / 1024 ** 2).toFixed(1)} MiB`;
  return `${Math.ceil(bytes / 1024)} KiB`;
}

export default function ClientBuilds() {
  const [platform, setPlatform] = useState<ClientBuildPlatform>('windows-x64');
  const [appName, setAppName] = useState('');
  const [previewResult, setPreviewResult] = useState<{
    key: string;
    data: ClientBuildPreview | null;
    error: string;
  } | null>(null);
  const [previewAttempt, setPreviewAttempt] = useState(0);
  const previewRegion = useRef<HTMLDivElement>(null);
  const [configured, setConfigured] = useState<boolean | null>(null);
  const [builds, setBuilds] = useState<ClientBuild[]>([]);
  const [busy, setBusy] = useState('');
  const [error, setError] = useState('');
  const [refresh, setRefresh] = useState(0);
  const timezone = useTimezone();
  const previewKey = JSON.stringify([platform, appName, refresh, previewAttempt]);

  useEffect(() => {
    let current = true;
    let timer: number | undefined;
    async function load() {
      try {
        const result = await api.listClientBuilds();
        if (!current) return;
        setConfigured(result.configured);
        setBuilds(result.builds);
        if (result.builds.some((build) => build.status === 'queued' || build.status === 'building')) {
          timer = window.setTimeout(load, 5000);
        }
      } catch (err) {
        if (current) setError(err instanceof Error ? err.message : '無法載入建置工作');
      }
    }
    void load();
    return () => { current = false; window.clearTimeout(timer); };
  }, [refresh]);

  useEffect(() => {
    let current = true;
    const timer = window.setTimeout(() => {
      api.previewClientBuild(platform, appName)
        .then((result) => {
          if (current) setPreviewResult({ key: previewKey, data: result, error: '' });
        })
        .catch(() => {
          if (current) setPreviewResult({ key: previewKey, data: null, error: '無法取得安裝檔預覽。請重試；若仍失敗，請管理員檢查伺服器設定。' });
        });
    }, 300);
    return () => { current = false; window.clearTimeout(timer); };
  }, [platform, appName, previewKey]);

  async function run(key: string, action: () => Promise<unknown>, fallback: string) {
    setBusy(key);
    setError('');
    try {
      await action();
      setRefresh((value) => value + 1);
    } catch (err) {
      setError(err instanceof Error ? err.message : fallback);
    } finally {
      setBusy('');
    }
  }

  async function create(event: FormEvent) {
    event.preventDefault();
    await run('create', () => api.createClientBuild(platform, appName), '無法排定建置工作');
  }

  async function download(build: ClientBuild) {
    // review2-B N-02：未驗證產物下載前要求確認（升級前產物皆為未驗證，
    // 驗證失敗的產物根本不會變成 ready）。
    if (build.artifact_checked === false && !window.confirm('此安裝包未通過伺服器端結構驗證（升級前產物），下載前請先核對 SHA-256。確定要下載嗎？')) {
      return;
    }
    setBusy(build.id);
    setError('');
    try {
      const { blob, verified } = await api.downloadClientBuild(build.id);
      // R3-03：X-Artifact-Verified: false 時不可只 setError 就繼續下載——
      // 標頭是 list 欄位之外的第二道防線，須要求確認，拒絕即中止下載。
      if (!verified && !window.confirm('此安裝包的伺服器端驗證標頭為未驗證（與清單狀態不一致），請先核對 SHA-256 再安裝。確定要下載嗎？')) {
        setError('已取消下載：此安裝包未通過伺服器端驗證。');
        return;
      }
      const url = URL.createObjectURL(blob);
      const anchor = document.createElement('a');
      anchor.href = url;
      anchor.download = `rustdesk-${build.platform}-${build.id}.zip`;
      anchor.click();
      window.setTimeout(() => URL.revokeObjectURL(url), 1000);
      setRefresh((value) => value + 1);
    } catch (err) {
      setError(err instanceof Error ? err.message : '無法下載安裝檔');
    } finally {
      setBusy('');
    }
  }

  const activePreview = previewResult?.key === previewKey ? previewResult : null;
  const preview = activePreview?.data?.platform === platform ? activePreview.data : null;
  const minimumMacOS = preview?.minimum_macos;
  const warnings = preview?.warnings ?? [];
  const canCreate = configured && preview !== null && warnings.length === 0;

  return <>
    <PageHeader
      title="用戶端產生器"
      description="一鍵產生品牌化受控端安裝檔：自動帶入品牌與伺服器設定，由自設工作站建置簽署，完成後在此下載。"
    />
    <div className="stack">
      {error && <Alert tone="error">{error}</Alert>}
      {configured === false && <Alert tone="warning">這個伺服器尚未啟用安裝檔建置工作佇列（需設定 RUSTDESK_BUILD_TOKEN 與 RUSTDESK_ARTIFACT_DIR 並啟動原生工作站）。</Alert>}
      {configured && <Card title="產生安裝檔">
        <form className="stack" onSubmit={create}>
          <SelectField
            label="作業系統與架構"
            value={platform}
            onChange={(event) => {
              setPreviewResult(null);
              setPlatform(event.target.value as ClientBuildPlatform);
            }}
            hint={platform === 'macos-arm64'
              ? minimumMacOS
                ? `最低系統版本：macOS ${minimumMacOS}（限 Apple Silicon）`
                : activePreview ? '無法確認 macOS 最低系統版本。' : '正在查詢 macOS 最低系統版本…'
              : undefined}
          >
            {Object.entries(PLATFORM_NAMES).map(([key, label]) => <option key={key} value={key}>{label}</option>)}
          </SelectField>
          <Field
            label="應用程式名稱（選填）"
            value={appName}
            onChange={(event) => {
              setPreviewResult(null);
              setAppName(event.target.value);
            }}
            placeholder={preview?.app_name || '使用目前品牌名稱'}
            hint="留空使用目前品牌設定。可使用文字、數字、空格、連字號、底線與句點。"
          />
          <div className="build-preview-region" ref={previewRegion} tabIndex={-1} role="group" aria-label="安裝檔預覽">
            <AsyncSection loading={!activePreview} error={activePreview?.error ?? ''} isEmpty={!preview}
              empty={<p>後端未提供所選平台的預覽。請切換平台後再試。</p>}
              onRetry={() => {
                previewRegion.current?.focus();
                setPreviewAttempt((value) => value + 1);
              }} skeletonRows={2}>
          {preview && <div className="stack" aria-label="將帶入的設定預覽">
            <div className="row" style={{ alignItems: 'center', gap: 'var(--space-3)' }}>
              {preview.logo_data
                ? <img src={preview.logo_data} alt="品牌圖示預覽" style={{ maxHeight: 48, maxWidth: 48, objectFit: 'contain' }} />
                : <span className="text-muted">{preview.has_logo ? '品牌圖示非 PNG，無法用於建置' : '未設定品牌圖示'}</span>}
              <strong>{preview.app_name}</strong>
              <span className="text-muted">{PLATFORM_NAMES[preview.platform]}</span>
            </div>
            <dl className="stack" style={{ gap: 'var(--space-1)' }}>
              <div className="row"><dt className="text-muted">ID Server</dt><dd>{preview.id_server || '未設定'}</dd></div>
              <div className="row"><dt className="text-muted">API Server</dt><dd>{preview.api_server || '未設定'}</dd></div>
              <div className="row"><dt className="text-muted">伺服器金鑰指紋</dt><dd>{preview.key_fingerprint || '未設定'}</dd></div>
              <div className="row"><dt className="text-muted">安裝檔保留</dt><dd>{preview.retention_days > 0 ? `${preview.retention_days} 天後自動過期` : '不自動過期'}</dd></div>
              <div className="row"><dt className="text-muted">儲存用量</dt><dd>{formatSize(preview.usage_bytes)}{preview.quota_bytes > 0 ? ` / ${formatSize(preview.quota_bytes)}` : ''}</dd></div>
            </dl>
          </div>}
            </AsyncSection>
          </div>
          {warnings.map((warning) => <Alert key={warning} tone="warning">{warning}</Alert>)}
          <div className="form-actions">
            <SubmitButton loading={busy === 'create'} disabled={!canCreate}>產生安裝檔</SubmitButton>
          </div>
        </form>
      </Card>}
      <Card title="建置紀錄" actions={<button className="btn btn--sm" type="button" onClick={() => { setError(''); setRefresh((value) => value + 1); }}>
        <Icon name="refresh" size={14} />重新整理
      </button>}>
        {builds.length === 0 ? <p className="text-muted">{configured === null && !error ? '載入中…' : '目前沒有安裝檔。'}</p> :
          <div className="table-wrap">
            <table className="table">
              <caption className="sr-only">用戶端安裝檔建置紀錄</caption>
              <thead><tr><th scope="col">品牌</th><th scope="col">平台</th><th scope="col">申請時間</th><th scope="col">狀態</th><th scope="col">安裝包</th><th scope="col" className="table__actions">操作</th></tr></thead>
              <tbody>{builds.map((build) => <tr key={build.id}>
                <td>{build.app_name}</td>
                <td>{build.platform === 'macos-x64' ? 'macOS Intel DMG（歷史）' : PLATFORM_NAMES[build.platform]}</td>
                <td>{formatDateTime(build.created_at, timezone)}</td>
                <td>
                  <StatusBadge tone={STATUS[build.status].tone}>{STATUS[build.status].label}</StatusBadge>
                  {build.status === 'building' && <div className="text-muted">
                    {STAGES[build.progress_stage ?? ''] ?? '建置中'}
                    {build.progress_percent !== null && ` ${build.progress_percent}%`}
                    {build.attempts > 1 && `（第 ${build.attempts} 次嘗試）`}
                  </div>}
                  {build.status === 'queued' && build.attempts > 0 && <div className="text-muted">等待工作站重新領取（已嘗試 {build.attempts} 次）</div>}
                  {build.status === 'failed' && <div>
                    {FAILURES[build.failure ?? ''] ?? '請查看工作站紀錄'}
                    {build.failure_detail && <div className="text-muted">{build.failure_detail}</div>}
                  </div>}
                  {build.status === 'ready' && build.expires_at && <div className="text-muted">效期至 {formatDateTime(build.expires_at, timezone)}</div>}
                  {build.status === 'ready' && build.artifact_checked === false && <div className="text-muted">未驗證：未通過伺服器端結構驗證（升級前產物），下載前請核對 SHA-256；安裝包未經簽章驗證，內容仍可能被竄改。</div>}
                </td>
                <td>
                  {build.size_bytes !== null ? formatSize(build.size_bytes) : '—'}
                  {build.sha256 && <div className="text-muted" title={build.sha256}>SHA-256 {build.sha256.slice(0, 12)}…</div>}
                  {build.download_count > 0 && <div className="text-muted">已下載 {build.download_count} 次</div>}
                </td>
                <td className="table__actions">
                  {build.status === 'ready' && <button type="button" className="btn btn--sm" disabled={!!busy} onClick={() => void download(build)}>
                    <Icon name="download" size={14} />{busy === build.id ? '下載中…' : '下載 ZIP'}
                  </button>}
                  {(build.status === 'queued' || build.status === 'building') && <button type="button" className="btn btn--sm" disabled={!!busy}
                    onClick={() => { if (window.confirm('確定取消這個建置？')) void run(`cancel-${build.id}`, () => api.cancelClientBuild(build.id), '無法取消建置'); }}>
                    取消
                  </button>}
                  {(build.status === 'failed' || build.status === 'cancelled' || build.status === 'expired') && build.platform !== 'macos-x64' && <button type="button" className="btn btn--sm" disabled={!!busy}
                    onClick={() => void run(`retry-${build.id}`, () => api.retryClientBuild(build.id), '無法重試建置')}>
                    <Icon name="refresh" size={14} />重試
                  </button>}
                  {build.status !== 'queued' && build.status !== 'building' && <button type="button" className="btn btn--sm" disabled={!!busy}
                    onClick={() => { if (window.confirm('確定刪除這筆建置紀錄與安裝檔？刪除後無法復原。')) void run(`delete-${build.id}`, () => api.deleteClientBuild(build.id), '無法刪除建置'); }}>
                    <Icon name="trash" size={14} />刪除
                  </button>}
                </td>
              </tr>)}</tbody>
            </table>
          </div>}
      </Card>
    </div>
  </>;
}

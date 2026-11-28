import { useEffect, useState, type FormEvent } from 'react';
import { api, type ClientBuild, type ClientBuildPlatform } from '../api';
import { Alert } from '../components/Feedback';
import { SelectField, SubmitButton } from '../components/Form';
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
} as const;

const FAILURES: Record<string, string> = {
  expired: '工作逾時',
  minimum_macos_changed: '請重新建置 macOS 27.2 安裝檔',
  platform_retired: '平台已停用',
};

export default function ClientBuilds() {
  const [platform, setPlatform] = useState<ClientBuildPlatform>('windows-x64');
  const [configured, setConfigured] = useState<boolean | null>(null);
  const [builds, setBuilds] = useState<ClientBuild[]>([]);
  const [busy, setBusy] = useState('');
  const [error, setError] = useState('');
  const [refresh, setRefresh] = useState(0);
  const timezone = useTimezone();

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

  async function create(event: FormEvent) {
    event.preventDefault();
    setBusy('create');
    setError('');
    try {
      await api.createClientBuild(platform);
      setRefresh((value) => value + 1);
    } catch (err) {
      setError(err instanceof Error ? err.message : '無法排定建置工作');
    } finally {
      setBusy('');
    }
  }

  async function download(build: ClientBuild) {
    setBusy(build.id);
    setError('');
    try {
      const blob = await api.downloadClientBuild(build.id);
      const url = URL.createObjectURL(blob);
      const anchor = document.createElement('a');
      anchor.href = url;
      anchor.download = `rustdesk-${build.platform}-${build.id}.zip`;
      anchor.click();
      window.setTimeout(() => URL.revokeObjectURL(url), 1000);
    } catch (err) {
      setError(err instanceof Error ? err.message : '無法下載安裝檔');
    } finally {
      setBusy('');
    }
  }

  return <>
    <PageHeader
      title="原生安裝檔"
      description="使用目前的品牌和伺服器設定建置受控端，下載包含簽署檔、來源與 SHA-256 的安裝包。"
    />
    <div className="stack">
      {error && <Alert tone="error">{error}</Alert>}
      {configured === false && <Alert tone="warning">這個伺服器尚未啟用安裝檔建置工作佇列。</Alert>}
      {configured && <Card title="排定建置">
        <form className="stack" onSubmit={create}>
          <SelectField label="作業系統與架構" value={platform} onChange={(event) => setPlatform(event.target.value as ClientBuildPlatform)}>
            {Object.entries(PLATFORM_NAMES).map(([key, label]) => <option key={key} value={key}>{label}</option>)}
          </SelectField>
          {platform === 'macos-arm64' && <p className="text-muted">需要 macOS 27.2 或更新版本。</p>}
          <div className="form-actions"><SubmitButton loading={busy === 'create'}>排定建置</SubmitButton></div>
        </form>
      </Card>}
      <Card title="建置紀錄" actions={<button className="btn btn--sm" type="button" onClick={() => { setError(''); setRefresh((value) => value + 1); }}>
        <Icon name="refresh" size={14} />重新整理
      </button>}>
        {builds.length === 0 ? <p className="text-muted">{configured === null && !error ? '載入中…' : '目前沒有安裝檔。'}</p> :
          <div className="table-wrap">
            <table className="table">
              <caption className="sr-only">原生安裝檔建置紀錄</caption>
              <thead><tr><th scope="col">品牌</th><th scope="col">平台</th><th scope="col">申請時間</th><th scope="col">狀態</th><th scope="col" className="table__actions">操作</th></tr></thead>
              <tbody>{builds.map((build) => <tr key={build.id}>
                <td>{build.app_name}</td><td>{build.platform === 'macos-x64' ? 'macOS Intel DMG（歷史）' : PLATFORM_NAMES[build.platform]}</td>
                <td>{formatDateTime(build.created_at, timezone)}</td>
                <td><StatusBadge tone={STATUS[build.status].tone}>{STATUS[build.status].label}</StatusBadge>
                  {build.status === 'failed' && <span> {FAILURES[build.failure ?? ''] ?? '請查看工作站紀錄'}</span>}
                </td>
                <td className="table__actions">{build.status === 'ready' && <button type="button" className="btn btn--sm" disabled={!!busy} onClick={() => void download(build)}>
                  <Icon name="download" size={14} />{busy === build.id ? '下載中…' : '下載 ZIP'}
                </button>}</td>
              </tr>)}</tbody>
            </table>
          </div>}
      </Card>
    </div>
  </>;
}

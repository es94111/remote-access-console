import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { api, Strategy } from '../api';
import Icon from '../components/Icon';
import StrategyEditor from '../strategy/StrategyEditor';
import { Alert, AsyncSection, EmptyState } from '../components/Feedback';
import { Field } from '../components/Form';
import { Card, PageHeader, StatusBadge } from '../components/Page';
import { useDeploymentMode } from '../context/DeploymentModeContext';
import { modeCopy } from '../deploymentMode';
import { fallbackCatalog, indexStrategyOptions, loadStrategyCatalog, STRATEGY_CATALOG_SNAPSHOT_VERSION, type StrategyCatalog, type StrategyCatalogState } from '../strategy/catalog';
import { matchesStrategyKey, readStrategyKeys, strategyKeyLabels } from '../strategyList';
import '../styles/strategies.css';

function StrategyCatalogNotice({ state }: { state: StrategyCatalogState }) {
  const fallbackVersion = STRATEGY_CATALOG_SNAPSHOT_VERSION;
  if (state.source === 'api') {
    if (state.catalog.version === fallbackVersion) return null;
    return <Alert tone="info">伺服器策略目錄 v{state.catalog.version} 與內建備援 v{fallbackVersion} 版本不同；目前使用伺服器目錄。</Alert>;
  }
  const reason = state.reason === 'legacy' ? '伺服器使用未標版本的舊策略目錄'
    : state.reason === 'unavailable' ? '目前無法取得伺服器策略目錄'
    : state.apiVersion === undefined ? '伺服器策略目錄格式不符'
    : `伺服器策略目錄 v${state.apiVersion} 格式不符`;
  return <Alert tone="warning">{reason}；設定標籤暫用內建備援目錄 v{fallbackVersion}。</Alert>;
}

function StrategySettingsSummary({ name, keys, catalogLabels }: {
  name: string;
  keys: string[] | null;
  catalogLabels: ReadonlyMap<string, string>;
}) {
  if (keys === null) return <span className="text-muted">無法讀取設定鍵</span>;
  if (keys.length === 0) return <span className="text-muted">0 個設定鍵</span>;

  const labels = strategyKeyLabels(keys, catalogLabels);
  return (
    <>
      <span className="tnum">{keys.length} 個設定鍵</span>
      <ul className="strategy-summary__preview" role="list" aria-label="前 3 個設定鍵">
        {labels.slice(0, 3).map(({ key, label }) => <li key={key}>{label}</li>)}
      </ul>
      <details className="strategy-summary__details">
        <summary>設定鍵摘要<span className="sr-only">：{name}</span></summary>
        <ul className="strategy-summary__keys">
          {labels.map(({ key, label }) => (
            <li key={key}>{label === key ? <code>{key}</code> : <>{label}（<code>{key}</code>）</>}</li>
          ))}
        </ul>
      </details>
    </>
  );
}

export default function Strategies() {
  const mode = useDeploymentMode();
  const [strategies, setStrategies] = useState<Strategy[]>([]);
  const [catalogState, setCatalogState] = useState<StrategyCatalogState | null>(null);
  const catalog = catalogState?.catalog;
  const catalogLabels = useMemo(() => {
    const labels = new Map<string, string>();
    if (catalog) {
      for (const [key, option] of indexStrategyOptions(catalog)) labels.set(key, option.label);
    }
    return labels;
  }, [catalog]);
  const [keyQuery, setKeyQuery] = useState('');
  const strategyRows = useMemo(() => strategies.map((strategy) => ({
    strategy,
    keys: readStrategyKeys(strategy.settings),
  })), [strategies]);
  const matchingRows = strategyRows.filter(({ keys }) => matchesStrategyKey(keys, keyQuery));
  const [error, setError] = useState('');
  const [actionError, setActionError] = useState('');
  const [loading, setLoading] = useState(true);
  const [editor, setEditor] = useState<{ strategy: Strategy | null; catalog: StrategyCatalog } | null>(null);
  const createButton = useRef<HTMLButtonElement>(null);

  const load = useCallback(async (showLoading = true) => {
    if (showLoading) setLoading(true);
    setError('');
    try {
      setStrategies(await api.listStrategies());
    } catch (err) {
      setError(err instanceof Error ? err.message : '無法取得策略清單');
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => { load(); }, [load]);

  useEffect(() => {
    let active = true;
    void loadStrategyCatalog(api.getStrategyCatalog).then((state) => {
      if (active) setCatalogState(state);
    });
    return () => { active = false; };
  }, []);

  function openEditor(strategy: Strategy | null) {
    // Pin the catalog so a late API response cannot change fields mid-edit.
    setEditor({ strategy, catalog: catalog ?? fallbackCatalog });
    setActionError('');
  }

  async function remove(s: Strategy) {
    if (!confirm(`確定刪除策略「${s.name}」？此策略及其指派將移除，其他策略不受影響。`)) return;
    setActionError('');
    try {
      await api.deleteStrategy(s.guid);
      await load();
    } catch (err) {
      setActionError(err instanceof Error ? err.message : '刪除策略失敗');
    }
  }

  async function duplicate(s: Strategy) {
    setActionError('');
    try {
      await api.duplicateStrategy(s.guid);
      await load();
    } catch (err) {
      setActionError(err instanceof Error ? err.message : '複製策略失敗');
    }
  }

  return (
    <>
      <PageHeader
        title="策略"
        description={modeCopy[mode].strategies}
        actions={
          <button ref={createButton} type="button" className="btn btn--primary" onClick={() => openEditor(null)}>
            <Icon name="plus" size={16} />新增策略
          </button>
        }
      />

      {actionError && <Alert tone="error">{actionError}</Alert>}
      {catalogState && <StrategyCatalogNotice state={catalogState} />}

      <Card flush>
        <AsyncSection
          loading={loading}
          error={error}
          isEmpty={strategies.length === 0}
          onRetry={load}
          empty={
            <EmptyState
              icon="layers"
              title="尚未建立任何策略"
              description="建立策略後，可指派給使用者、設備或設備群組。"
              action={
                <button type="button" className="btn btn--primary" onClick={() => openEditor(null)}>
                  <Icon name="plus" size={16} />新增策略
                </button>
              }
            />
          }
        >
          <div className="strategy-list__filter">
            <Field
              label="依設定鍵名搜尋"
              type="search"
              value={keyQuery}
              onChange={(e) => setKeyQuery(e.target.value)}
              hint="輸入全部或部分鍵名，例如 clipboard。不搜尋設定值。"
            />
            <p className="text-muted" role="status">符合的策略：{matchingRows.length} 筆</p>
          </div>
          {matchingRows.length === 0 ? (
            <EmptyState
              title="沒有符合的策略"
              description="請試試其他鍵名，或清除搜尋以顯示全部策略。"
            />
          ) : (
            <div className="table-wrap">
              <table className="table strategy-list__table">
                <caption className="sr-only">策略列表</caption>
                <thead>
                  <tr>
                    <th scope="col">名稱</th>
                    <th scope="col">狀態</th>
                    <th scope="col">設定</th>
                    <th scope="col" className="table__actions">操作</th>
                  </tr>
                </thead>
                <tbody>
                  {matchingRows.map(({ strategy: s, keys }) => (
                    <tr key={s.guid}>
                      <td>{s.name}</td>
                      <td>
                        <StatusBadge tone={s.enabled ? 'success' : 'warning'}>
                          {s.enabled ? '啟用' : '停用'}
                        </StatusBadge>
                      </td>
                      <td><StrategySettingsSummary name={s.name} keys={keys} catalogLabels={catalogLabels} /></td>
                      <td className="table__actions">
                        <div className="strategy-list__actions">
                          <button type="button" className="btn btn--sm" onClick={() => openEditor(s)}>
                            <Icon name="settings" size={14} />編輯
                          </button>
                          <button type="button" className="btn btn--sm" onClick={() => duplicate(s)}>
                            <Icon name="copy" size={14} />複製
                          </button>
                          <button type="button" className="btn btn--sm btn--danger" onClick={() => remove(s)}>
                            <Icon name="trash" size={14} />刪除
                          </button>
                        </div>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </AsyncSection>
      </Card>

      {editor && (
        <StrategyEditor strategy={editor.strategy} catalog={editor.catalog}
          enabledHint={mode === 'managed' ? '若此策略排在第一順位，受控端下次同步時會撤回仍由此策略控制的設定，不會改套下一順位。' : '此開關變更的是策略的啟用狀態。'}
          returnFocusFallback={createButton}
          onClose={() => setEditor(null)}
          onSave={async (draft) => {
            if (editor.strategy) await api.updateStrategy(editor.strategy.guid, draft);
            else await api.createStrategy(draft);
            await load(false);
            setEditor(null);
          }}
        />
      )}
    </>
  );
}
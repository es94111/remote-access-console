import { useId, useLayoutEffect, useMemo, useRef, useState, type FormEvent, type RefObject } from 'react';
import type { Strategy } from '../api';
import { Alert } from '../components/Feedback';
import { CheckField, Field, SubmitButton } from '../components/Form';
import Modal from '../components/Modal';
import { indexStrategyOptions, STRATEGY_CATEGORIES, type StrategyCatalog, type StrategyOption } from './catalog';
import { fieldError, formKeys, formValue, parseSettings, serializeSettings, setFormValue, validateSettings, type JsonEntries } from './editor';

const categoryLabels = { permissions: '權限', security: '安全', session: '工作階段', network: '網路' };
const emptyEntries: JsonEntries = new Map();
type StrategyDraft = { name: string; enabled: boolean; settings: string };

export default function StrategyEditor({ strategy, catalog, enabledHint, returnFocusFallback, onClose, onSave }: {
  strategy: Strategy | null;
  catalog: StrategyCatalog;
  enabledHint: string;
  returnFocusFallback: RefObject<HTMLElement | null>;
  onClose: () => void;
  onSave: (draft: StrategyDraft) => Promise<unknown>;
}) {
  const formId = useId();
  const jsonId = useId();
  const toggleRef = useRef<HTMLButtonElement>(null);
  const jsonRef = useRef<HTMLTextAreaElement>(null);
  const formRef = useRef<HTMLFormElement>(null);
  const [focusTarget, setFocusTarget] = useState<'json' | 'toggle' | null>(null);
  const [name, setName] = useState(strategy?.name ?? '');
  const [enabled, setEnabled] = useState(strategy?.enabled ?? true);
  const original = strategy?.settings ?? '{}';
  const initial = useMemo(() => parseSettings(original), [original]);
  const previous = 'entries' in initial ? initial.entries : emptyEntries;
  const [seed, setSeed] = useState(previous);
  const [entries, setEntries] = useState(previous);
  const [json, setJson] = useState(original);
  const [mode, setMode] = useState<'form' | 'json'>('entries' in initial ? 'form' : 'json');
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState('');
  const options = useMemo(() => indexStrategyOptions(catalog), [catalog]);
  const parsed = useMemo(() => parseSettings(json), [json]);
  const formErrors = validateSettings(entries, previous, options);
  const jsonErrors = 'entries' in parsed ? validateSettings(parsed.entries, previous, options) : new Map<string, string>();
  const unchangedHistoricalText = !!strategy && json === original && 'error' in parsed;
  const unknown = [...entries].filter(([key]) => !options.has(key));

  useLayoutEffect(() => {
    if (focusTarget === 'json') jsonRef.current?.focus();
    if (focusTarget === 'toggle') toggleRef.current?.focus();
    if (focusTarget) setFocusTarget(null);
  }, [focusTarget]);

  function focusInvalid() {
    formRef.current?.querySelector<HTMLElement>('[aria-invalid="true"]')?.focus();
  }

  function switchMode() {
    if (mode === 'form') {
      if (formErrors.size) return focusInvalid();
      // Preserve exact text on a no-op, including formatting typed in JSON mode.
      if (entries !== seed) setJson(serializeSettings(entries));
      setMode('json');
      setFocusTarget('json');
    } else {
      if ('error' in parsed || jsonErrors.size) {
        jsonRef.current?.focus();
        return;
      }
      setSeed(parsed.entries);
      setEntries(parsed.entries);
      setMode('form');
      setFocusTarget('toggle');
    }
  }

  async function submit(e: FormEvent<HTMLFormElement>) {
    e.preventDefault();
    if (!name.trim() || saving) return;
    if (mode === 'form' && formErrors.size) return focusInvalid();
    if (mode === 'json' && !unchangedHistoricalText && ('error' in parsed || jsonErrors.size)) return focusInvalid();
    const settings = mode === 'form' && entries !== seed ? serializeSettings(entries) : json;
    setSaveError('');
    setSaving(true);
    try {
      await onSave({ name: name.trim(), enabled, settings });
    } catch (err) {
      setSaveError(err instanceof Error ? err.message : '儲存策略失敗');
    } finally {
      setSaving(false);
    }
  }

  return (
    <Modal size="lg" returnFocusFallback={returnFocusFallback} title={strategy ? '編輯策略' : '新增策略'}
      description="依分類設定要套用的選項。未設定的選項不會寫入策略。"
      onClose={() => { if (!saving) onClose(); }}
      footer={<>
        <button type="button" className="btn" disabled={saving} onClick={onClose}>取消</button>
        <SubmitButton loading={saving} form={formId} loadingText="儲存中…">
          {strategy ? '儲存' : '建立策略'}
        </SubmitButton>
      </>}
    >
      <form id={formId} ref={formRef} className="stack strategy-editor" onSubmit={submit}>
        {saveError && <Alert tone="error">{saveError}</Alert>}
        <Field label="名稱" value={name} onChange={(e) => setName(e.target.value)} required readOnly={saving} />
        <CheckField label="啟用" checked={enabled} onChange={(e) => setEnabled(e.target.checked)} hint={enabledHint} disabled={saving} />
        <div>
          <button ref={toggleRef} type="button" className="btn" onClick={switchMode} disabled={saving}>
            {mode === 'form' ? '切換至進階 JSON' : '切換至分類表單'}
          </button>
        </div>
        {mode === 'json' ? (
          <div className="field">
            <label className="field__label" htmlFor={jsonId}>設定（進階 JSON）</label>
            <textarea id={jsonId} ref={jsonRef} className="textarea input--mono" rows={10}
              value={json} spellCheck={false} autoCapitalize="off" readOnly={saving}
              onChange={(e) => setJson(e.target.value)}
              aria-invalid={(!unchangedHistoricalText && 'error' in parsed) || jsonErrors.size > 0 || undefined}
              aria-describedby={`${jsonId}-hint ${jsonId}-errors`}
            />
            <p id={`${jsonId}-hint`} className="field__hint">設定須為 JSON 物件。既有未知鍵可原樣保留或移除，但不能新增或修改。</p>
            <div id={`${jsonId}-errors`} aria-live="polite">
              {'error' in parsed && <p className={unchangedHistoricalText ? 'field__hint' : 'field__error'}>
                {unchangedHistoricalText ? '此策略含無法轉換為表單的歷史設定。仍可原樣儲存；若要編輯設定，請先修正下面的問題。' : null} {parsed.error}
              </p>}
              {jsonErrors.size > 0 && <ul className="strategy-editor__errors">
                {[...jsonErrors].map(([key, message]) => <li className="field__error" key={key}><code>{JSON.stringify(key)}</code>：{message}</li>)}
              </ul>}
            </div>
          </div>
        ) : (
          <>
            {STRATEGY_CATEGORIES.map((category) => {
              const fields = catalog.options.filter((option) => option.category === category);
              if (!fields.length) return null;
              return (
                <fieldset className="strategy-editor__category" key={category}>
                  <legend>{categoryLabels[category]}</legend>
                  {fields.flatMap((option) => formKeys(option, seed).map((key) => (
                    <OptionField key={key} option={option} settingKey={key} entries={entries} seed={seed}
                      error={formErrors.get(key)} disabled={saving}
                      update={(entry) => setEntries((current) => setFormValue(current, key, entry))} />
                  )))}
                </fieldset>
              );
            })}
            {unknown.length > 0 && <section className="strategy-editor__category" aria-labelledby={`${formId}-unknown`}>
              <h3 id={`${formId}-unknown`}>未知鍵（唯讀）</h3>
              <p className="field__hint">分類表單不會變更這些既有設定。</p>
              <dl className="strategy-editor__retained">
                {unknown.map(([key, { raw }]) => <div key={key}><dt><code>{JSON.stringify(key)}</code></dt><dd><code>{raw}</code></dd></div>)}
              </dl>
            </section>}
          </>
        )}
      </form>
    </Modal>
  );
}

type Entry = ReturnType<typeof formValue>;

function OptionField({ option, settingKey, entries, seed, error, disabled, update }: {
  option: StrategyOption;
  settingKey: string;
  entries: JsonEntries;
  seed: JsonEntries;
  error?: string;
  disabled: boolean;
  update: (entry: Entry | undefined) => void;
}) {
  const id = useId();
  const entry = entries.get(settingKey);
  const historic = entry && seed.get(settingKey) === entry && fieldError(option, entry);
  const describedBy = `${id}-hint ${id}-error`;
  const isBoolean = option.type === 'bool';
  const setValue = (input: string | boolean) => update(formValue(option, input));
  return (
    <div className="field strategy-editor__option">
      {historic ? <p className="field__label">{option.label} <code>({settingKey})</code></p>
        : <label className="field__label" htmlFor={id}>{option.label} <code>({settingKey})</code></label>}
      {historic ? <p className="field__hint">此歷史值原樣保留，請使用進階 JSON 修改：<code>{entry.raw}</code></p> : isBoolean ? (
        <select id={id} className="select" aria-describedby={describedBy} disabled={disabled}
          value={!entry ? 'unset' : entry.value === true || entry.value === 'Y' ? 'on' : 'off'}
          onChange={(e) => e.target.value === 'unset' ? update(undefined) : setValue(e.target.value === 'on')}>
          <option value="unset">未設定</option>
          <option value="on">設定為開啟</option>
          <option value="off">設定為關閉</option>
        </select>
      ) : option.type === 'enum' ? (
        <select id={id} className="select" aria-invalid={!!error || undefined} aria-describedby={describedBy} disabled={disabled}
          value={entry ? String(entry.value) : 'unset'}
          onChange={(e) => e.target.value === 'unset' ? update(undefined) : setValue(e.target.value)}>
          <option value="unset">未設定</option>
          {option.choices.map((choice) => <option key={choice} value={choice}>{choice}</option>)}
        </select>
      ) : (
        <>
          <select id={id} className="select" aria-describedby={describedBy} disabled={disabled}
            value={entry ? 'set' : 'unset'} onChange={(e) => e.target.value === 'unset' ? update(undefined) : setValue('')}>
            <option value="unset">未設定</option>
            <option value="set">設定值</option>
          </select>
          {entry && <>
            <label className="field__label" htmlFor={`${id}-value`}>{option.label}的值{option.type === 'number' ? option.unit === 'minutes' ? '（分鐘）' : '（連接埠）' : ''}</label>
            <input id={`${id}-value`} className="input input--mono" type="text"
              inputMode={option.type === 'number' ? 'numeric' : undefined}
              spellCheck={false} autoCapitalize="off" readOnly={disabled}
              value={String(entry.value)} onChange={(e) => setValue(e.target.value)}
              aria-invalid={!!error || undefined} aria-describedby={describedBy} />
          </>}
        </>
      )}
      <p className="field__hint" id={`${id}-hint`}>{option.description}{settingKey !== option.key ? '（沿用既有別名）' : ''}</p>
      <div id={`${id}-error`} aria-live="polite">{error && <p className="field__error">{error}</p>}</div>
    </div>
  );
}

import { useId, type InputHTMLAttributes, type ReactNode, type SelectHTMLAttributes } from 'react';
import Icon from './Icon';

interface FieldProps extends Omit<InputHTMLAttributes<HTMLInputElement>, 'id' | 'className'> {
  label: string;
  /** 常駐輔助說明，不用 placeholder 代替標籤或說明 */
  hint?: string;
  error?: string;
  mono?: boolean;
}

/** 每個輸入都有可見標籤；錯誤訊息緊鄰欄位下方並綁定 aria-describedby。 */
export function Field({ label, hint, error, mono, required, ...rest }: FieldProps) {
  const id = useId();
  const hintId = `${id}-hint`;
  const errId = `${id}-err`;
  const describedBy = [hint ? hintId : null, error ? errId : null].filter(Boolean).join(' ');

  return (
    <div className="field">
      <label className="field__label" htmlFor={id}>
        {label}
        {required && <span className="field__required" aria-hidden="true">*</span>}
        {required && <span className="sr-only">（必填）</span>}
      </label>
      <input
        {...rest}
        id={id}
        required={required}
        className={`input${mono ? ' input--mono' : ''}`}
        aria-invalid={error ? true : undefined}
        aria-describedby={describedBy || undefined}
      />
      {hint && !error && <p className="field__hint" id={hintId}>{hint}</p>}
      {error && (
        <p className="field__error" id={errId}>
          <Icon name="alert" size={13} />{error}
        </p>
      )}
    </div>
  );
}

interface SelectFieldProps extends Omit<SelectHTMLAttributes<HTMLSelectElement>, 'id' | 'className'> {
  label: string;
  hint?: string;
  /** 表格內的緊湊下拉；標籤僅供輔助技術讀取 */
  compact?: boolean;
  children: ReactNode;
}

export function SelectField({ label, hint, compact, children, ...rest }: SelectFieldProps) {
  const id = useId();
  const hintId = `${id}-hint`;

  if (compact) {
    return (
      <>
        <label className="sr-only" htmlFor={id}>{label}</label>
        <select {...rest} id={id} className="select select--sm">{children}</select>
      </>
    );
  }

  return (
    <div className="field">
      <label className="field__label" htmlFor={id}>{label}</label>
      <select {...rest} id={id} className="select" aria-describedby={hint ? hintId : undefined}>
        {children}
      </select>
      {hint && <p className="field__hint" id={hintId}>{hint}</p>}
    </div>
  );
}

interface CheckFieldProps extends Omit<InputHTMLAttributes<HTMLInputElement>, 'id' | 'type' | 'className'> {
  label: string;
  hint?: string;
}

export function CheckField({ label, hint, ...rest }: CheckFieldProps) {
  const id = useId();
  return (
    <label className="checkbox" htmlFor={id}>
      <input {...rest} id={id} type="checkbox" />
      <span className="checkbox__text">
        {label}
        {hint && <span className="checkbox__hint">{hint}</span>}
      </span>
    </label>
  );
}

interface SubmitButtonProps {
  loading?: boolean;
  disabled?: boolean;
  children: ReactNode;
  loadingText?: string;
  block?: boolean;
  /** 按鈕位於 form 之外時（例如對話框頁尾），以 id 連結要送出的表單 */
  form?: string;
}

/** 送出中停用按鈕並顯示進度，避免重複提交。 */
export function SubmitButton({ loading, disabled, children, loadingText = '處理中…', block, form }: SubmitButtonProps) {
  return (
    <button type="submit" form={form} className={`btn btn--primary${block ? ' btn--block' : ''}`} disabled={loading || disabled}>
      {loading && <span className="btn__spinner" aria-hidden="true" />}
      {loading ? loadingText : children}
    </button>
  );
}

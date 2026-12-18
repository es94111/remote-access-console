import { useCallback, useEffect, useId, useRef, type ReactNode, type RefObject } from 'react';
import Icon from './Icon';

interface ModalProps {
  title: string;
  description?: string;
  onClose: () => void;
  children: ReactNode;
  footer?: ReactNode;
  size?: 'md' | 'lg';
  returnFocusFallback?: RefObject<HTMLElement | null>;
}

/**
 * 對話框：Esc 或點擊遮罩可關閉、焦點鎖在內部、關閉後焦點回到觸發元素。
 * 遮罩帶模糊是為了表示背景暫時不可互動，不是裝飾。
 */
export default function Modal({ title, description, onClose, children, footer, size = 'md', returnFocusFallback }: ModalProps) {
  const titleId = useId();
  const descId = useId();
  const dialogRef = useRef<HTMLDivElement>(null);
  const restoreFocusRef = useRef<HTMLElement | null>(null);
  // onClose 常為行內函式（每次渲染皆為新參照），若直接放入 effect 依賴會在父元件
  // 重新渲染時重啟 effect，導致 focusables()[0].focus() 把焦點搶回第一個可聚焦元素
  // （即標題列的關閉按鈕），使用者輸入時焦點會被「跳走」。改以 ref 持有最新值，
  // effect 只在掛載時執行一次。
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  const focusables = useCallback(() => {
    const root = dialogRef.current;
    if (!root) return [] as HTMLElement[];
    return Array.from(
      root.querySelectorAll<HTMLElement>(
        'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])'
      )
    ).filter((el) => el.offsetParent !== null);
  }, []);

  // 初次開啟時聚焦第一個欄位；優先選表單輸入框而非標題列的關閉按鈕，
  // 避免焦點落在裝飾性按鈕上。
  useEffect(() => {
    restoreFocusRef.current = document.activeElement as HTMLElement | null;
    const items = focusables();
    const firstInput = items.find((el) => el.tagName === 'INPUT' || el.tagName === 'SELECT' || el.tagName === 'TEXTAREA');
    (firstInput ?? items[0])?.focus();

    const prevOverflow = document.body.style.overflow;
    document.body.style.overflow = 'hidden';

    function onKeyDown(e: KeyboardEvent) {
      if (e.key === 'Escape') {
        e.stopPropagation();
        onCloseRef.current();
        return;
      }
      if (e.key !== 'Tab') return;
      const list = focusables();
      if (list.length === 0) return;
      const first = list[0];
      const last = list[list.length - 1];
      if (e.shiftKey && document.activeElement === first) {
        e.preventDefault();
        last.focus();
      } else if (!e.shiftKey && document.activeElement === last) {
        e.preventDefault();
        first.focus();
      }
    }

    document.addEventListener('keydown', onKeyDown, true);
    return () => {
      document.removeEventListener('keydown', onKeyDown, true);
      document.body.style.overflow = prevOverflow;
      const trigger = restoreFocusRef.current;
      if (trigger?.isConnected && trigger !== document.body) trigger.focus();
      else returnFocusFallback?.current?.focus();
    };
  }, [focusables, returnFocusFallback]);

  return (
    <div
      className="modal-scrim"
      onMouseDown={(e) => { if (e.target === e.currentTarget) onClose(); }}
    >
      <div
        ref={dialogRef}
        className={`modal${size === 'lg' ? ' modal--lg' : ''}`}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={description ? descId : undefined}
      >
        <div className="modal__header">
          <div style={{ flex: 1, minWidth: 0 }}>
            <h2 className="modal__title" id={titleId}>{title}</h2>
            {description && <p className="modal__desc" id={descId}>{description}</p>}
          </div>
          <button type="button" className="btn btn--ghost btn--icon" onClick={onClose} aria-label="關閉對話框">
            <Icon name="close" />
          </button>
        </div>
        <div className="modal__body">{children}</div>
        {footer && <div className="modal__footer">{footer}</div>}
      </div>
    </div>
  );
}

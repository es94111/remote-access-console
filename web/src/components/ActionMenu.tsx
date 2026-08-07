import { useEffect, useRef, useState } from 'react';
import Icon, { type IconName } from './Icon';

export interface MenuAction {
  label: string;
  icon?: IconName;
  onSelect: () => void;
  danger?: boolean;
  /** 於分隔線之後呈現，用來把危險動作與一般動作分開 */
  separated?: boolean;
}

/**
 * 溢位動作選單。表格列動作超過兩個時收進這裡，
 * 避免一列塞滿七顆按鈕造成誤點與橫向捲動。
 */
export default function ActionMenu({ actions, label = '更多操作' }: { actions: MenuAction[]; label?: string }) {
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    function onDocDown(e: MouseEvent) {
      if (!ref.current?.contains(e.target as Node)) setOpen(false);
    }
    function onKey(e: KeyboardEvent) {
      if (e.key === 'Escape') setOpen(false);
    }
    document.addEventListener('mousedown', onDocDown);
    document.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('mousedown', onDocDown);
      document.removeEventListener('keydown', onKey);
    };
  }, [open]);

  return (
    <div className="menu" ref={ref}>
      <button
        type="button"
        className="btn btn--sm btn--icon"
        aria-label={label}
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => setOpen((v) => !v)}
      >
        <Icon name="more" size={16} />
      </button>
      {open && (
        <div className="menu__list" role="menu">
          {actions.map((a) => (
            <div key={a.label} style={{ display: 'contents' }}>
              {a.separated && <div className="menu__sep" role="separator" />}
              <button
                type="button"
                role="menuitem"
                className={`menu__item${a.danger ? ' menu__item--danger' : ''}`}
                onClick={() => { setOpen(false); a.onSelect(); }}
              >
                {a.icon && <Icon name={a.icon} size={15} />}
                {a.label}
              </button>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

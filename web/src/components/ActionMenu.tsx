import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import Icon, { type IconName } from './Icon';

export interface MenuAction {
  label: string;
  icon?: IconName;
  onSelect: () => void;
  danger?: boolean;
  /** 於分隔線之後呈現，用來把危險動作與一般動作分開 */
  separated?: boolean;
}

interface MenuPos {
  top: number;
  left: number;
}

/**
 * 溢位動作選單。表格列動作超過兩個時收進這裡，
 * 避免一列塞滿七顆按鈕造成誤點與橫向捲動。
 *
 * 選單透過 portal 渲染到 <body> 並以 fixed 定位，避免被
 * .table-wrap 的 overflow-x:auto 裁切（內容無法完整一次顯示）。
 * 開啟時鎖定 body 捲動，避免選單隨背景捲走；位置會依視窗邊界自動修正。
 */
export default function ActionMenu({ actions, label = '更多操作' }: { actions: MenuAction[]; label?: string }) {
  const [open, setOpen] = useState(false);
  const [pos, setPos] = useState<MenuPos | null>(null);
  const btnRef = useRef<HTMLButtonElement>(null);
  const listRef = useRef<HTMLDivElement>(null);

  // 開啟時鎖定 body 捲動，避免選單隨背景捲走。
  useEffect(() => {
    if (!open) return;
    const prev = document.body.style.overflow;
    document.body.style.overflow = 'hidden';
    return () => {
      document.body.style.overflow = prev;
    };
  }, [open]);

  // 點擊選單外部或按 Esc 關閉。
  useEffect(() => {
    if (!open) return;
    function onDocDown(e: MouseEvent) {
      if (listRef.current?.contains(e.target as Node)) return;
      if (btnRef.current?.contains(e.target as Node)) return;
      setOpen(false);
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

  // 開啟時先以按鈕位置為基準計算（靠右對齊按鈕右緣）。
  useLayoutEffect(() => {
    if (!open) {
      setPos(null);
      return;
    }
    const btn = btnRef.current;
    if (!btn) return;
    const rect = btn.getBoundingClientRect();
    setPos({ top: rect.bottom + 4, left: rect.right });
  }, [open]);

  // 選單渲染後量測實際尺寸，依視窗邊界修正位置。
  useLayoutEffect(() => {
    if (!open || !pos) return;
    const list = listRef.current;
    const btn = btnRef.current;
    if (!list || !btn) return;
    const w = list.offsetWidth;
    const h = list.offsetHeight;
    const btnRect = btn.getBoundingClientRect();
    const margin = 8;

    // 水平：預設選單右緣對齊按鈕右緣；超出視窗左緣改為對齊按鈕左緣；仍超出則貼齊視窗。
    let left = btnRect.right;
    if (left - w < margin) left = btnRect.left + w;
    if (left > window.innerWidth - margin) left = window.innerWidth - margin;

    // 垂直：預設在按鈕下方；空間不足則改為在按鈕上方。
    let top = btnRect.bottom + 4;
    if (top + h > window.innerHeight - margin) top = Math.max(margin, btnRect.top - h - 4);

    setPos((p) => (p && p.top === top && p.left === left ? p : { top, left }));
  }, [open, pos]);

  return (
    <>
      <button
        ref={btnRef}
        type="button"
        className="btn btn--sm btn--icon"
        aria-label={label}
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => setOpen((v) => !v)}
      >
        <Icon name="more" size={16} />
      </button>
      {open &&
        pos &&
        createPortal(
          <div
            ref={listRef}
            className="menu__list menu__list--fixed"
            role="menu"
            style={{ top: pos.top, left: pos.left, transform: 'translateX(-100%)' }}
          >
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
          </div>,
          document.body,
        )}
    </>
  );
}

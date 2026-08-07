import { useEffect, useState } from 'react';
import Icon, { type IconName } from './Icon';

type Theme = 'system' | 'light' | 'dark';

const STORAGE_KEY = 'rustdesk-admin-theme';
const ORDER: Theme[] = ['system', 'light', 'dark'];
const META: Record<Theme, { icon: IconName; label: string }> = {
  system: { icon: 'system', label: '跟隨系統' },
  light: { icon: 'sun', label: '亮色' },
  dark: { icon: 'moon', label: '深色' },
};

function readTheme(): Theme {
  const v = localStorage.getItem(STORAGE_KEY);
  return v === 'light' || v === 'dark' ? v : 'system';
}

/** system 時不寫 data-theme，交由 prefers-color-scheme 決定。 */
function applyTheme(theme: Theme) {
  const root = document.documentElement;
  if (theme === 'system') root.removeAttribute('data-theme');
  else root.setAttribute('data-theme', theme);
}

/** 在 React 掛載前套用主題，避免首次繪製時閃爍。 */
export function initTheme() {
  applyTheme(readTheme());
}

export default function ThemeToggle() {
  const [theme, setTheme] = useState<Theme>(readTheme);

  useEffect(() => {
    applyTheme(theme);
    if (theme === 'system') localStorage.removeItem(STORAGE_KEY);
    else localStorage.setItem(STORAGE_KEY, theme);
  }, [theme]);

  const next = ORDER[(ORDER.indexOf(theme) + 1) % ORDER.length];

  return (
    <button
      type="button"
      className="sidebar__action"
      onClick={() => setTheme(next)}
      aria-label={`外觀：${META[theme].label}，點擊切換為${META[next].label}`}
    >
      <Icon name={META[theme].icon} />
      外觀：{META[theme].label}
    </button>
  );
}

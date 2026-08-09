import { createContext, useContext, useEffect, useState, type ReactNode } from 'react';
import { api, type BrandingPublic } from '../api';

interface BrandingContextValue {
  branding: BrandingPublic;
  loading: boolean;
  /** 重新載入品牌設定（設定變更後呼叫）。 */
  refresh: () => void;
}

const DEFAULT: BrandingPublic = {
  app_name: '',
  logo_url: '',
  primary_color: '',
  login_subtitle: '',
};

const BrandingContext = createContext<BrandingContextValue>({
  branding: DEFAULT,
  loading: true,
  refresh: () => {},
});

export function BrandingProvider({ children }: { children: ReactNode }) {
  const [branding, setBranding] = useState<BrandingPublic>(DEFAULT);
  const [loading, setLoading] = useState(true);
  const [nonce, setNonce] = useState(0);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    api
      .getBranding()
      .then((b) => {
        if (!cancelled) {
          setBranding(b);
          applyBranding(b);
        }
      })
      .catch(() => {
        if (!cancelled) applyBranding(DEFAULT);
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [nonce]);

  const refresh = () => setNonce((n) => n + 1);

  return (
    <BrandingContext.Provider value={{ branding, loading, refresh }}>
      {children}
    </BrandingContext.Provider>
  );
}

/** 套用品牌到 document：標題、主題色 CSS 變數。 */
function applyBranding(b: BrandingPublic) {
  const name = b.app_name.trim() || 'RustDesk Server';
  document.title = `${name} 管理主控台`;
  if (b.primary_color.trim()) {
    document.documentElement.style.setProperty('--brand-primary', b.primary_color.trim());
  } else {
    document.documentElement.style.removeProperty('--brand-primary');
  }
}

export function useBranding() {
  return useContext(BrandingContext);
}
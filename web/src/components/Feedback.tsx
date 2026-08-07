import type { ReactNode } from 'react';
import Icon, { type IconName } from './Icon';

type AlertTone = 'error' | 'success' | 'info' | 'warning';

const ALERT_ICON: Record<AlertTone, IconName> = {
  error: 'alert',
  success: 'check',
  info: 'info',
  warning: 'alert',
};

const ALERT_LABEL: Record<AlertTone, string> = {
  error: '錯誤',
  success: '成功',
  info: '提示',
  warning: '警告',
};

interface AlertProps {
  tone: AlertTone;
  children: ReactNode;
  /** 錯誤訊息應附帶可行動的修復方式 */
  action?: ReactNode;
}

/**
 * 行內提示。錯誤使用 role="alert" 即時播報，其他狀態用 polite 不搶焦點。
 * 顏色之外同時有圖示與文字前綴，不單靠顏色傳達語意。
 */
export function Alert({ tone, children, action }: AlertProps) {
  return (
    <div
      className={`alert alert--${tone}`}
      role={tone === 'error' ? 'alert' : 'status'}
      aria-live={tone === 'error' ? 'assertive' : 'polite'}
    >
      <Icon name={ALERT_ICON[tone]} />
      <div className="alert__body">
        <span className="sr-only">{ALERT_LABEL[tone]}：</span>
        {children}
      </div>
      {action}
    </div>
  );
}

interface EmptyStateProps {
  icon?: IconName;
  title: string;
  description?: string;
  action?: ReactNode;
}

/** 無資料時說明原因與下一步，不留白畫面。 */
export function EmptyState({ icon = 'inbox', title, description, action }: EmptyStateProps) {
  return (
    <div className="state">
      <div className="state__icon"><Icon name={icon} size={20} /></div>
      <p className="state__title">{title}</p>
      {description && <p className="state__desc">{description}</p>}
      {action && <div className="state__action">{action}</div>}
    </div>
  );
}

interface ErrorStateProps {
  message: string;
  onRetry: () => void;
}

/** 載入失敗時提供重試路徑，而不是空表格。 */
export function ErrorState({ message, onRetry }: ErrorStateProps) {
  return (
    <div className="state" role="alert">
      <div className="state__icon"><Icon name="alert" size={20} /></div>
      <p className="state__title">載入失敗</p>
      <p className="state__desc">{message}</p>
      <div className="state__action">
        <button type="button" className="btn" onClick={onRetry}>
          <Icon name="refresh" size={16} />重新載入
        </button>
      </div>
    </div>
  );
}

/** 骨架屏：預留與實際表格相近的高度，避免資料到位時版面位移。 */
export function TableSkeleton({ rows = 5 }: { rows?: number }) {
  return (
    <div className="skeleton-table" aria-hidden="true">
      {Array.from({ length: rows }, (_, i) => (
        <div className="skeleton-line" key={i}>
          <span className="skeleton skeleton--row" />
          <span className="skeleton skeleton--row" />
          <span className="skeleton skeleton--row" />
          <span className="skeleton skeleton--row" />
        </div>
      ))}
    </div>
  );
}

interface AsyncSectionProps {
  loading: boolean;
  error: string;
  isEmpty: boolean;
  empty: ReactNode;
  onRetry: () => void;
  children: ReactNode;
  skeletonRows?: number;
}

/**
 * 統一資料區塊的四種狀態：載入中 / 失敗 / 空 / 有資料。
 * 載入中另以 aria-busy 播報，讓讀屏使用者知道畫面正在更新。
 */
export function AsyncSection({
  loading, error, isEmpty, empty, onRetry, children, skeletonRows = 5,
}: AsyncSectionProps) {
  if (loading) {
    return (
      <div aria-busy="true">
        <span className="sr-only" role="status">載入中…</span>
        <TableSkeleton rows={skeletonRows} />
      </div>
    );
  }
  if (error) return <ErrorState message={error} onRetry={onRetry} />;
  if (isEmpty) return <>{empty}</>;
  return <>{children}</>;
}

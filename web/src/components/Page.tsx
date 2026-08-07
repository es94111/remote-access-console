import type { ReactNode } from 'react';

interface PageHeaderProps {
  title: string;
  description?: string;
  actions?: ReactNode;
}

/** 每頁一致的標題區：標題 + 一句用途說明 + 右側主要動作（每頁僅一個主要 CTA）。 */
export function PageHeader({ title, description, actions }: PageHeaderProps) {
  return (
    <header className="page-header">
      <div className="page-header__text">
        <h1 className="page-header__title">{title}</h1>
        {description && <p className="page-header__desc">{description}</p>}
      </div>
      {actions && <div className="page-header__actions">{actions}</div>}
    </header>
  );
}

interface StatusBadgeProps {
  tone: 'success' | 'danger' | 'warning' | 'info' | 'neutral';
  children: ReactNode;
  /** 狀態點僅作輔助，文字才是主要載體 */
  dot?: boolean;
}

export function StatusBadge({ tone, children, dot = true }: StatusBadgeProps) {
  const cls = tone === 'neutral' ? 'badge' : `badge badge--${tone}`;
  return (
    <span className={cls}>
      {dot && <span className="badge__dot" aria-hidden="true" />}
      {children}
    </span>
  );
}

interface CardProps {
  title?: string;
  description?: string;
  actions?: ReactNode;
  /** 內容為整塊表格時關閉內距 */
  flush?: boolean;
  children: ReactNode;
  footer?: ReactNode;
}

export function Card({ title, description, actions, flush, children, footer }: CardProps) {
  return (
    <section className={`card${flush ? ' card--flush' : ''}`}>
      {(title || description || actions) && (
        <div className="card__header">
          <div style={{ minWidth: 0 }}>
            {title && <h2 className="card__title">{title}</h2>}
            {description && <p className="card__desc">{description}</p>}
          </div>
          {actions && <div className="row">{actions}</div>}
        </div>
      )}
      <div className="card__body">{children}</div>
      {footer && <div className="card__footer">{footer}</div>}
    </section>
  );
}

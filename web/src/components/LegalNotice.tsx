/**
 * 商標與授權聲明：本系統為非官方自架專案，未獲 RustDesk 背書。
 * 連結至未登入可存取的合規頁（AGPL-3.0 對應原始碼下載）。
 */
export default function LegalNotice({ className }: { className?: string }) {
  return (
    <p className={className ? `legal-notice ${className}` : 'legal-notice'}>
      非官方專案，未獲 RustDesk / Purslane Tech 背書；RustDesk 為其商標。
      <a href="/api/compliance" target="_blank" rel="noreferrer">
        授權與原始碼
      </a>
    </p>
  );
}

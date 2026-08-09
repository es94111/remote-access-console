/**
 * RustDesk 品牌標誌：藍底圓角方塊 + 白色 wifi 圖形。
 * 底色套用 --brand-primary（未設定時回退預設藍），與全站主題一致；
 * 同時是瀏覽器分頁 favicon（public/favicon.svg）的來源圖形。
 * 品牌名稱一律顯示在標誌旁，故標誌本身對輔助技術隱藏。
 */
interface BrandMarkProps {
  size?: number;
  className?: string;
}

export default function BrandMark({ size = 24, className }: BrandMarkProps) {
  return (
    <svg
      className={className}
      width={size}
      height={size}
      viewBox="0 0 24 24"
      aria-hidden="true"
      focusable="false"
    >
      <rect width="24" height="24" rx="5.5" fill="var(--brand-primary, #2563eb)" />
      <path
        d="M5 13a10 10 0 0 1 14 0M8.5 16.5a5 5 0 0 1 7 0M2 8.82a15 15 0 0 1 20 0M12 20h.01"
        fill="none"
        stroke="#fff"
        strokeWidth={1.75}
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}

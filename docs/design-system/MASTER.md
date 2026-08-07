# RustDesk Server 管理主控台 — 設計系統（Master）

這份文件是主控台前端 (`web/`) 的視覺與互動唯一準則。新增頁面或元件前先讀這裡；
若某頁需要偏離規則，在 `docs/design-system/pages/<page>.md` 記錄例外，該檔優先於本文件。

## 1. 產品定位與風格判定

| 面向 | 結論 |
|---|---|
| 產品類型 | 自架基礎設施管理主控台（遠端協作工具 + 開發者工具 + 資料密集管理的混合） |
| 主風格 | **Data-Dense Dashboard + Flat / Minimalism** |
| 次風格 | Dark Mode（等一級公民，非附加選項） |
| 儀表板型態 | Real-Time Monitoring + Data-Dense |
| 配色重點 | 信任藍主色 + 中性灰階 + 狀態紅綠燈（綠/琥珀/紅） |
| 刻意避開 | Glassmorphism、Neumorphism、裝飾性漸層與陰影、emoji 圖示 |

判定理由：本產品的核心畫面是表格與稽核紀錄，清晰度優先於視覺表現。
管理員常在低光環境或長時間值機下使用，因此深色模式與亮色模式同等重要。

## 2. 色彩

所有顏色以語意 token 定義於 `web/src/styles/tokens.css`。
**元件與頁面禁止寫死 hex**，一律使用 `var(--*)`。

- 版面：`--bg` / `--surface` / `--surface-2` / `--surface-3` / `--overlay`
- 文字：`--fg`（內文）/ `--fg-muted`（次要，仍達 4.5:1）/ `--fg-subtle`（僅裝飾與停用態，**不可承載資訊**）
- 主色：`--primary` 系列
- 狀態：`--success` / `--warning` / `--danger`，各自附 `-soft`（底色）與 `-soft-fg`（其上文字）
- 導覽：`--nav-*`，兩種主題共用深色側邊欄以維持品牌識別

對比要求：內文 ≥ 4.5:1、大字與 UI 圖形 ≥ 3:1，亮色與深色**分別驗證**，不可假設亮色數值可沿用。
狀態顏色一律搭配文字或圖示（`StatusBadge` 帶狀態點 + 文字），不單靠顏色傳達語意。

### 主題切換

三態：`system`（預設，不寫 `data-theme`，交由 `prefers-color-scheme`）/ `light` / `dark`。
`index.html` 內嵌腳本在 bundle 載入前套用，避免深色使用者看到白底閃爍。

## 3. 字體

自架環境**不外連 Google Fonts**（離線／內網部署與外部請求隱私考量），
使用系統字族並在有安裝時優先採用 Inter / JetBrains Mono。

- `--font-sans`：介面與內文
- `--font-mono`：設備 ID、GUID、IP/CIDR、密鑰、備用碼 — 這類值必須等寬，避免誤讀
- 數值欄位加 `.tnum` / `table__num`（tabular-nums），資料更新時欄寬不跳動

字級固定用 token：`--text-xs 12` / `sm 13` / `base 14` / `md 16` / `lg 18` / `xl 22` / `2xl 28`。
內文行高 1.55，說明文字寬度上限 68ch。

## 4. 間距、圓角、陰影

- 間距只用 4/8 節奏：`--space-1..7`（4/8/12/16/24/32/48）
- 圓角：`--radius-sm 6` / `md 8` / `lg 12` / `pill`
- 陰影只有三階：`--shadow-1`（卡片）/ `--shadow-2`（浮起）/ `--shadow-3`（對話框、抽屜）。**不得臨時寫新的陰影值。**
- 內容區最大寬度 1360px；側邊欄 216px

## 5. 元件約定

| 元件 | 檔案 | 用途 |
|---|---|---|
| `Icon` | `components/Icon.tsx` | 全站唯一圖示集（內嵌 SVG，24 格線，stroke 1.75）。**禁止 emoji 當圖示。** |
| `PageHeader` / `Card` / `StatusBadge` | `components/Page.tsx` | 頁首、卡片、狀態標籤 |
| `Alert` / `EmptyState` / `ErrorState` / `AsyncSection` | `components/Feedback.tsx` | 四種資料狀態的統一處理 |
| `Field` / `SelectField` / `CheckField` / `SubmitButton` | `components/Form.tsx` | 一律有可見標籤、常駐 hint、欄位下方錯誤 |
| `Modal` | `components/Modal.tsx` | Esc / 點遮罩關閉、焦點鎖定、關閉後焦點歸位 |
| `ActionMenu` | `components/ActionMenu.tsx` | 列動作超過兩個時收進溢位選單 |

**每個資料區塊都要走 `AsyncSection`**，明確處理「載入中 / 失敗 / 空 / 有資料」四態：
載入中顯示骨架屏（保留版面高度，避免 CLS）、失敗提供重試按鈕、
空狀態說明原因與下一步，而不是留白或空表格。

**每頁只有一個主要 CTA**（`btn--primary`），其餘動作視覺上次一級。
危險動作用 `btn--danger` / `menu__item--danger`，並在溢位選單中以分隔線隔開。

## 6. 互動與無障礙（不可妥協）

- 焦點環一律可見（`:focus-visible`，2px + 2px offset），**永不移除**
- 點擊區最小 44×44px；圖示按鈕視覺可小，用 `::after` 擴大實際命中區
- 表單：可見標籤（不用 placeholder 代替）、錯誤在欄位正下方、`aria-invalid` + `aria-describedby`
- 錯誤訊息說明**原因與修復方式**，不只說「失敗」
- 破壞性操作前確認；一次性密鑰／備用碼明確標示「只顯示一次」
- 表格有 `<caption class="sr-only">` 與 `scope="col"`
- 導覽目前位置用 `aria-current="page"` + 左側指示條 + 粗體（不單靠顏色）
- 換頁後焦點移至 `#main`，並提供「跳至主要內容」連結
- 對話框：`role="dialog"` + `aria-modal` + 焦點鎖定 + Esc 關閉
- 動畫 120–240ms，進場 ease-out；全域尊重 `prefers-reduced-motion`

## 7. 響應式

斷點：640（輸入框放大避免 iOS 自動縮放）、900（側邊欄轉為抽屜 + 頂欄）。

- 手機輸入框 ≥ 16px 字級、≥ 44px 高
- 寬表格在 `.table-wrap` 內橫向捲動，**頁面本身永不橫向捲動**
- 抽屜開啟時有遮罩可點擊關閉，並尊重 `env(safe-area-inset-*)`
- 高度用 `100dvh`，不用 `100vh`

## 8. 交付前檢查

- [ ] 亮色與深色**各自**檢查對比，不是只看一種
- [ ] 375px 寬無橫向捲動（`document.scrollWidth === window.innerWidth`）
- [ ] 每個資料區塊都有載入／空／錯誤狀態
- [ ] 沒有 emoji 圖示、沒有寫死 hex、沒有臨時陰影值
- [ ] 所有互動元素可用鍵盤操作且焦點環可見
- [ ] `npm run build` 通過

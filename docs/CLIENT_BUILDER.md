# 用戶端產生器

管理後台「用戶端產生器」可一鍵產生品牌化受控端安裝檔，體驗對標官方 Server Pro
自訂用戶端產生器（Basic 方案起、Web Console 內產生、品牌與伺服器設定預先帶入），
差別在建置由**自設原生工作站**執行，不經官方 build service，私鑰不離開工作站。

## 操作流程

1. 選平台（Windows x64 MSI／macOS Apple Silicon DMG），可選填覆寫應用程式名稱。
2. 預覽將帶入的品牌名稱、圖示、ID Server、API Server、伺服器金鑰指紋、
   保留天數與儲存用量；設定不完整時顯示警告且無法送出。
3. 送出後工作進入佇列，工作站領取執行；後台即時顯示階段與百分比
   （準備／編譯／打包／上傳）、嘗試次數，失敗時顯示工作站回報的原因。
4. 完成後下載 ZIP（內含簽署安裝檔、SHA-256、建置設定與對應原始碼）。
   清單顯示大小、SHA-256、下載次數與效期；可取消進行中工作、
   重試失敗／已取消／已過期工作、刪除紀錄與安裝檔。

## 設定

| 環境變數 | 說明 |
|---|---|
| `RUSTDESK_BUILD_TOKEN` | 工作站驗證 token（≥32 字元）；未設定則產生器停用（fail-closed） |
| `RUSTDESK_ARTIFACT_DIR` | 安裝檔儲存目錄（絕對路徑、持久化磁碟） |
| `RUSTDESK_BUILD_RETENTION_DAYS` | 安裝檔保留天數，預設 30；0 = 不自動過期。逾期每小時清理並標記「已過期」 |
| `RUSTDESK_BUILD_QUOTA_BYTES` | 安裝檔總容量上限，預設 10 GiB；0 = 不限。達上限時拒絕新工作與上傳 |

工作站部署（私有 HTTPS 入口、簽署憑證、工具鏈）見
[受管模式部署指南](managed-deployment.md)「原生簽署工作站」。

## 權限與限制

- 需要 `client-builds:manage` 權限；非管理員只能看到與操作自己申請的工作，
  管理員可看全部。注意：管理員建立的 API token 若含此權限，同樣可操作所有
  使用者的工作（含刪除），請僅核發給可信自動化。建立、取消、重試、刪除、
  下載、工作站上傳與失敗皆寫入主控台審計。
- 每位使用者同時最多 3 個、全系統最多 20 個排隊／建置中工作；
  同一使用者同平台同品牌名稱的進行中工作不可重複建立。
- 品牌名稱只允許文字、數字、空格、連字號、底線與句點（擋 shell／路徑注入與
  Windows 保留名稱）；品牌圖示須為 2048 × 2048 以內的 PNG。
  後台品牌 logo 上傳僅接受 PNG／JPEG／WebP／GIF（不接受可夾帶 script 的 SVG）。
- 單一安裝包上限 600 MiB，須為 ZIP 且 SHA-256 相符才入庫。

## 工作站協定

工作站以 `Authorization: Bearer <RUSTDESK_BUILD_TOKEN>` 呼叫
`/api/internal/client-builds/*`（此入口只應經私有 HTTPS 反代暴露，
公開反代須封鎖 `/api/internal/`）：

| 端點 | 說明 |
|---|---|
| `POST claim` | 領取工作，回傳一次性 lease 與建置設定快照 |
| `POST {id}/progress` | 回報階段／百分比（白名單階段），同時延長 lease 作為心跳 |
| `PUT {id}/artifact` | 上傳 ZIP 安裝包（`X-Build-Lease`、`X-Build-SHA256`） |
| `GET {id}/artifact` | 查詢已上傳安裝包的 SHA-256（上傳重試確認） |
| `POST {id}/failure` | 回報失敗，可附 `detail` 說明（伺服器去控制字元、截斷並遮蔽 token 樣式字串） |

lease 為隨機 UUID，取消工作會立即作廢 lease，工作站後續上傳／回報一律被拒，
新版工作站收到進度回報 403 會中止建置。進度心跳延長 lease 上限為建立後 7 天。
失敗／已取消／已過期紀錄保留 90 天後自動清除。
舊版工作站（不回報進度／失敗說明）仍可運作，後台只顯示狀態。

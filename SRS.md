# 軟體需求規格（SRS）

## 8.2 版本歷程

| 版本 | 日期 | 簡短說明 |
|---|---|---|
| 0.14.3 | 2026-08-10 | 修正 `emailLogStatus` 查詢 Zeabur 即時狀態後未更新清單、僅以 `JSON.stringify` 塞入錯誤訊息欄位的問題：改為將回傳狀態寫回 `emailLogs` 對應項目；新增 `EmailLogStatus` 型別與 `emailStatusTone()`，`StatusBadge` 依 `delivered/sent`（success）、`bounced/failed/rejected`（danger）、`queued/pending`（warning）分色顯示，取代原本僅 `sent` 與其餘二分的顯示邏輯 |
| 0.14.2 | 2026-08-10 | GKE 部署新增 `geoip-data` PVC（API 專用，`/data/geoip`），Deployment 改 `Recreate` 策略避免與 RWO 磁碟競爭掛載；Zeabur template 新增 GeoIP 資料卷；兩者及 Docker Compose 文件均更新，重申「資料不存在或超過一週才會下載」的既有行為，更新服務不再重複下載 GeoIP 庫；API/Web image digest 同步更新至 v0.14.1 |
| 0.14.1 | 2026-08-10 | 修正 `SettingsCategoryGroup` 切換分類時未實際隱藏的問題：`.stack { display: flex }` 的 specificity 與 `[hidden]` 的 UA 樣式相同，導致非目前分類的表單仍以 flex 顯示並與目前分類重疊；新增 `.settings-category-group[hidden] { display: none }` 提高 specificity 修正 |
| 0.14.0 | 2026-08-10 | 新增 Windows 一鍵安裝包產生端點（`POST /api/admin/settings/client-installer/windows`）：伺服器下載釘選版本的官方 RustDesk Windows x64 MSI 並驗證 SHA-256 後打包為 ZIP，內含自我提權的 PowerShell 啟動器（驗證 MSI 雜湊與 Authenticode 簽章、`msiexec` 靜默安裝、套用 `--config` 連線設定並啟動用戶端）；自訂用戶端部署封裝與新端點改為預設讀取目前伺服器設定，僅在偵測失敗或手動覆寫時才需要填寫連線欄位 |
| 0.13.0 | 2026-08-10 | 設定頁重構為分類導覽（外觀與系統／安全與存取／登入整合／通知／伺服器與部署／資料與維護），左側 sidebar（桌面）／下拉選單（≤900px），以 `?section=` query param 深連結，切換分類時各表單 DOM 與未儲存輸入值以 `hidden` 屬性保留不卸載 |
| 0.12.0 | 2026-08-10 | 新增自訂用戶端部署封裝（config.json、配置字串與 Windows／Linux／macOS 套用指令），支援分離 ID（hbbs）、Relay（hbbr）與 API 端點；修正 GeoIP 非同步重載時的 blocking_write panic 與下載檔驗證 |
| 0.11.1 | 2026-08-10 | 修正 DB-IP 免費 GeoIP 庫下載網址改版（改為含年月檔名）導致 HTTP 404、GeoIP 更新失敗的問題 |
| 0.11.0 | 2026-08-09 | 新增用戶端配置字串（剪貼簿匯入／`--config`）與 hbbs 公開金鑰設定；修正 config.json 的 api→api-server 鍵名 |
| 0.10.0 | 2026-08-09 | 管理後台新增品牌標誌：favicon（public/favicon.svg）與 BrandMark 元件，登入頁與側邊欄預設顯示藍底 wifi 標誌，底色跟隨 --brand-primary |
| 0.9.2 | 2026-08-09 | 安全性修正：SAML 解析只信任通過 digest 驗證的 Assertion（防 signature wrapping 冒用）、審計上傳 detail/note 限制長度（防 disk DoS） |
| 0.9.1 | 2026-08-09 | 安全性修正：SAML XMLDSig 增加 digest 驗證（防內容竄改）、移除 JWT_SECRET/ADMIN_PASS 預設值、管理員登入暴力破解鎖定、API 權杖改 X-API-Token header、LDAP filter 跳脫、CSV formula 防護、set_note 所有權檢查；告警規則警報類型勾選 UI |
| 0.9.0 | 2026-08-09 | SAML 2.0 SSO（SP-initiated + XMLDSig 驗簽）、自訂品牌（白標）、告警通知（Webhook + Email）、設備連線歷史、設定備份/還原、Health check 端點 |
| 0.8.1 | 2026-08-08 | 安全性修正：升級 ldap3 至 0.12 連帶升級 rustls 0.23，移除含漏洞的 ring 0.16 與 rustls-webpki 0.101，全站 TLS 改用 ring 0.17.14 與 rustls-webpki 0.103.13 |
| 0.8.0 | 2026-08-08 | 多台中繼地理位置自動選擇（OSS 相容）：依設備群組區域或 GeoIP 國碼在 config.json 下載時挑選最近中繼；內建 MaxMind/DB-IP GeoIP 庫自動下載更新 |
| 0.7.0 | 2026-08-08 | 修正審計日誌中文說明無法解析的問題、儀表板近期活動新增日期時間、審計動作中文說明擴充 |
| 0.6.1 | 2026-08-08 | 修正 2FA TOTP 驗證時間計算錯誤（verify_otp 重複除以 step），驗證碼無法通過的問題 |
| 0.6.0 | 2026-08-08 | Zeabur Email 寄信與信件狀態查詢、中繼伺服器設定（relay_servers）、2FA 錯誤顯示修正、全站錯誤訊息繁中化 |
| 0.4.1 | 2026-08-08 | 修正深色模式下 2FA QR Code 對比度不足、無法掃描的問題 |
| 0.4.0 | 2026-08-08 | 2FA 設定新增 QR Code 掃描、審計日誌中文說明、修正操作選單裁切與線上設備數量 |
| 0.3.0 | 2026-08-08 | 新增 OIDC/LDAP 身分整合、策略與控制角色、稽核 CSV/API Token、通訊錄回收站及部署預設 |
| 0.2.0 | 2026-07-28 | 管理主控台設計系統、深色模式、響應式介面與無障礙改善 |

> 詳細功能設計與檔案異動請參考 `PLAN.md`、`README.md` 與 `docs/release-0.3.0-technical-notes.md`。

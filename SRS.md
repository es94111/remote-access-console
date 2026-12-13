# 軟體需求規格（SRS）

## 8.2 版本歷程

| 版本 | 日期 | 簡短說明 |
|---|---|---|
| 0.22.0 | 2026-12-13 | 升級/備份/還原權威指南（docs/UPGRADE_BACKUP_RESTORE.md）、Compose 備份還原腳本與 CI 備份→銷毀→還原演練；SECRET_ENCRYPTION_KEY 接線三種部署範本、Zeabur 錄影卷、錄影上限文件修正。 |
| 0.21.0 | 2026-12-13 | 安全修復版：第三輪稽核 76 項修復（密鑰加密、nonroot、映像釘版），見 docs/RELEASE-v0.21.0.md。 |
| 0.20.0 | 2026-12-13 | API 相容性防護：47 條端點契約清單對照 client 1.5.5 呼叫點、契約測試納入 CI、上游變化偵測腳本與相容矩陣；補齊 legacy 通訊錄、審計 guid／備註、currentUser 與 user.info 形狀、shared rule、switch-grant 簽章、SAML 欄位名；錯誤信封不洩漏內部細節、API token 權限範圍強制。 |
| 0.19.0 | 2026-12-12 | 用戶端產生器 UX：後台一鍵產生品牌化安裝檔（平台選擇、名稱覆寫、設定預覽、進度與失敗原因、取消／重試／刪除），安裝檔效期與配額、佇列防濫用、下載審計；品牌 logo 格式白名單擋 SVG。 |
| 0.18.0 | 2026-12-12 | 新增工作階段錄影儲存：用戶端上傳 MP4／WebM 錄影集中保存，後台依權限與角色範圍查詢、播放、下載、刪除；保存天數與容量上限可設定、逾期自動清理，存取寫入審計。功能預設關閉，管理員於後台啟用。 |
| 0.17.0 | 2026-12-12 | 受管模式新增 Web Client 經 WSS 連線，與原生控制端共用授權、ACL、停用、中斷與審計路徑；受管 WebSocket fail-closed，只接受 TLS 終止反代注入密鑰與真實 IP。另補齊 AGPL 合規標示、升級相依套件，GKE／Zeabur 範本 MySQL 升至 8.4.13.1。 |
| 0.16.2 | 2026-11-30 | 精簡 API 的 Debian 13 執行環境，移除造成高風險通報的非必要套件，保留舊版 Compose 探活相容性。 |
| 0.16.1 | 2026-11-30 | 更新 API 與網頁管理介面的依賴，替換停止維護的 Chrono，並更新建置工具鏈、MySQL 整合測試及容器安全更新。 |
| 0.16.0 | 2026-11-29 | 新增受管連線、工作階段中斷、原生 Windows MSI、macOS Apple Silicon DMG 與 iPhone TestFlight 建置流程，補強登入及設備授權。 |
| 0.15.6 | 2026-11-24 | 升級相依套件至最新版本：前端（React 19.3.1、Vite 8.3.8、React Router 7.18.6、@vitejs/plugin-react 6.3.0）與 API（jsonwebtoken 12、maxminddb 0.33、rsa 0.10、zip 9 及各項相容性更新）相依套件全數升級，遷移 jsonwebtoken／rsa／zip 破壞性 API 並補強 SAML 簽章 round-trip 測試；rsa 0.10 修補 RUSTSEC-2023-0071（Marvin Attack） |
| 0.15.5 | 2026-08-20 | 設備管理頁「作業系統」欄位修正：`/api/devices` 的 `os` 為空時退回 `platform`（與對外 `/api/peers` 一致），前端 `Devices.tsx` 亦改以 `d.os \|\| d.platform` 顯示，--assign／--deploy 註冊或尚未上傳系統資訊的設備不再顯示「—」 |
| 0.15.4 | 2026-08-17 | 設備管理頁新增線上狀態標示：清單依最近 5 分鐘設備心跳顯示每台設備的線上／離線狀態，線上設備統計與啟用／停用狀態分開計算，頁面停留時定期更新標示 |
| 0.15.3 | 2026-08-12 | 安全性修正：非管理員（委派角色）的資料範圍限制——`all_profiles`/`set_ab_password`/`share`/`unshare` 只能存取自己擁有或有 control 權限的通訊錄（防枚舉與越權）；儀表板 `stats` 依 `load_scope` 範圍統計使用者/設備/線上設備/通訊錄/審計數與近期審計（防全系統資料洩漏）；`device_history` 加入設備範圍檢查（防 IDOR）；`create_invite`/`create_user` 只有真正管理員能建立管理員帳號/邀請（防提權）；`send_email_code` 加入 60 秒寄信頻率限制與統一成功回應（防 email 轟炸與帳號枚舉）；`admin_login` 的 TOTP/Email 驗證碼失敗計入暴力破解鎖定 |
| 0.15.2 | 2026-08-11 | 審計日誌的使用者與設備改顯示完整名稱：`AuditLogOut` 新增 `user_name`/`device_name`，`list_audits`、`export_csv` 與 API Token 查詢（`admin_apitokens.rs::query_by_token`）的 SQL 改以 `LEFT JOIN users`/`devices` 撈取名稱（使用者優先取 `display_name`，未設定時退回 `name`；設備取 `name`），CSV 匯出新增 `user_name`/`device_name` 欄位；前端 `AuditLog` 介面與審計日誌頁改顯示名稱而非 `user_id`/`device_id` |
| 0.15.1 | 2026-08-11 | 修正主控台日期時間未依使用者設定的時區顯示的問題：伺服器回傳的日期欄位為無時區標記的 UTC 字串（`NaiveDateTime::to_string()` 的 `YYYY-MM-DD HH:MM:SS` 或 `DATE_FORMAT` 的 `YYYY-MM-DDTHH:MM:SS`），瀏覽器依 ES 規範會誤判為本機時區，導致換算到所選時區時偏差；`formatDateTime` 現在先補上 `Z` 以 UTC 解讀再換算。「使用者邀請」頁的到期時間原本直接顯示原始字串，改為與其他頁面一致依所選時區顯示 |
| 0.15.0 | 2026-08-11 | 補齊 Server Pro 差距：`/api/devices/cli` 與 `/api/devices/deploy` 支援 API Token（Bearer）認證與全 `--assign` 參數（user_name/strategy_name/address_book_*/device_group_name/note/device_username/device_name），deploy 回覆碼 OK/NOT_ENABLED/INVALID_INPUT/ID_TAKEN，新增 `require_deploy` 開關與 `devices.device_username` 欄位；管理角色三型態（global/individual/group_scoped，`admin_roles.role_type`/`scope` 欄位 + `user_admin_roles` 多對多表），`load_perms`/`load_scope` 依範圍過濾 list_users/list_devices/list_audits；設備搜尋 `?q=`（% 萬用字元）、批次指派設備端點、主控台 Email 登入驗證 2FA（`users.email_2fa_enabled`）、內建「Not Logged」控制角色；`web/nginx.conf` 加 `/ws/id`→21118、`/ws/relay`→21119 反代與 `/web/` 路由，GKE `rustdesk-core-ws` ClusterIP Service + Caddy `/ws/*` 反代，`scripts/fetch-web-client.sh` 建置 Web 用戶端 |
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

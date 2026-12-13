# RustDesk Server Pro 功能對照

一般模式使用官方開源 `hbbs`／`hbbr`。受管模式使用本專案建置的連線核心及受控端，透過自架 API 和管理後台執行連線授權。兩種模式的部署方式見[受管模式部署指南](managed-deployment.md)。

官方參考：

- [RustDesk Server Pro 功能清單](https://rustdesk.com/docs/zh-tw/self-host/rustdesk-server-pro/)
- [RustDesk 客戶端配置](https://rustdesk.com/docs/zh-tw/self-host/client-configuration/)

| 功能 | 本專案狀態 | 說明 |
|---|---|---|
| 管理後台、使用者、群組、通訊錄、設備與審計日誌 | 已提供 | 由自架 API 與管理後台處理。 |
| 2FA、OIDC、SAML、LDAP／AD、SMTP | 已提供 | 可在管理後台設定，依部署環境完成身分與寄信服務整合。 |
| 中繼伺服器清單與依區域選擇 | 受管模式支援 | 建立連線時從健康的中繼選擇，依設備群組、兩端地理距離、國別和設定順序決定。既有連線沿用原路徑。 |
| 策略、控制角色與管理角色 | 已提供 | 受管端同步策略並套用控制角色，管理角色限制後台操作範圍。 |
| 自訂用戶端設定與部署封裝 | 已提供 | 產生時會優先讀取目前伺服器設定；偵測不正確時才手動覆寫。可產生 `config.json`、可匯入的伺服器配置字串，以及 Windows、Linux、macOS 的套用指令。另可產生 Windows x64 ZIP：內含未改寫的官方 MSI 與安裝後自動套用 ID、Relay、API、公開金鑰的啟動器。 |
| 自訂客戶端二進位建置（用戶端產生器） | 已提供 | 後台「用戶端產生器」一鍵產生：選平台、品牌名稱可覆寫、伺服器設定自動帶入並預覽，佇列進度／失敗原因即時顯示，可取消、重試、刪除；安裝檔有效期（預設 30 天）與總容量配額（預設 10 GiB），下載寫入審計。自設工作站建置及簽署 Windows x64 MSI 與 Apple Silicon DMG 並提供對應原始碼，不經官方 build service。Mac 最低版本為 27.2。見 [CLIENT_BUILDER.md](CLIENT_BUILDER.md)。 |
| Rendezvous 層 ACL、停用設備、查看／中斷活動連線 | 受管模式支援 | 同時使用受管連線核心及已部署的受控端，可在直連或中繼時執行 ACL，並從主控台中斷工作階段。 |
| API 相容性防護 | 已提供 | 用戶端相容端點有契約清單（`upstream/api-contract.json`，含上游呼叫點與已知差異）、CI 契約測試（路由／授權邊界／錯誤信封／回應形狀）與上游變化偵測腳本；相容矩陣與升級檢查清單見 [API_COMPATIBILITY.md](API_COMPATIBILITY.md)。已知差異：錄影上傳為自訂認證協定、heartbeat 一般模式不下發策略、switch-grant 僅受管設備可通過。 |
| API 權杖與 CLI 指派 | 部分提供 | 可設定權限與效期，支援審計查詢、CLI 指派、部署與受管操作。各端點也會檢查建立者目前的權限及設備範圍。 |
| 工作階段錄影儲存 | 已提供（延伸） | 用戶端以 `POST /api/record` 上傳 MP4／WebM 錄影（上游無認證 chunk 協定疑似不可達，本專案改用需登入的自訂協定），後台可依權限與角色範圍查詢、播放、下載、刪除；保存天數、單檔（預設 512 MiB）與總容量上限可設定，逾期自動清理，存取寫入審計。預設關閉，儲存目錄與備份見 [RECORDINGS.md](RECORDINGS.md)。 |
| Web Client 與 WSS 反向代理 | 受管模式支援 | Web Client 經 WSS 反代（`/ws/id`、`/ws/relay`）連入受管核心，走與原生控制端相同的登入、ACL、停用設備、控制角色與審計；活動連線可查看（標示 Web）並中斷。須設定 `RUSTDESK_MANAGED_WS_SECRET` 並由 TLS 終止反代注入，未設定時受管 WebSocket 保持關閉。Web Client 靜態檔仍需自行建置部署（見 `scripts/fetch-web-client.sh`）。 |
| 升級、備份、還原與遷移主機 | 已提供 | 權威指南 [UPGRADE_BACKUP_RESTORE.md](UPGRADE_BACKUP_RESTORE.md)：備份清單（MySQL、hbbs 金鑰、密鑰設定、錄影、建置產物、GKE PVC）、升級前檢查清單與版號跳躍原則、回滾判斷（映像回滾 vs 資料還原）、三種部署（Compose／GKE／Zeabur）各自程序；Compose 備份/還原腳本化（`scripts/backup-compose.sh`、`scripts/restore-compose.sh`）並由 CI 演練（備份→銷毀→還原→驗證）持續證明。GKE／Zeabur 程序尚未實機演練，文件已如實標明。 |

## 部署時的選擇

- 需要連線層存取控制與中斷時，依[受管模式部署指南](managed-deployment.md)建置連線核心和受控端。
- 使用官方開源版客戶端批次套用伺服器設定時，可使用本專案的部署封裝。Windows 使用者可解壓一鍵安裝 ZIP 後執行啟動器。

# RustDesk Server Pro 功能對照

本專案以官方開源 `hbbs`／`hbbr` 為連線層，另提供自架 API 與管理後台。下表說明與 RustDesk Server Pro 公開功能的目前差異，避免把可用的管理功能誤解為官方 Pro 授權或服務。

官方參考：

- [RustDesk Server Pro 功能清單](https://rustdesk.com/docs/zh-tw/self-host/rustdesk-server-pro/)
- [RustDesk 客戶端配置](https://rustdesk.com/docs/zh-tw/self-host/client-configuration/)

| 功能 | 本專案狀態 | 說明 |
|---|---|---|
| 管理後台、使用者、群組、通訊錄、設備與審計日誌 | 已提供 | 由自架 API 與管理後台處理。 |
| 2FA、OIDC、SAML、LDAP／AD、SMTP | 已提供 | 可在管理後台設定，依部署環境完成身分與寄信服務整合。 |
| 中繼伺服器清單與依區域選擇 | 部分提供 | 重新產生或套用設定時，會依設備群組或 GeoIP 挑選一台中繼；不是 Pro 在連線期間持續執行的最近中繼選擇。 |
| 策略、控制角色與管理角色 | 部分提供 | 管理資料與介面可建立及指派；開源 `hbbs`／`hbbr` 不會接收這些資料，所以無法在 rendezvous／relay 層強制執行。 |
| 自訂用戶端設定與部署封裝 | 已提供 | 產生時會優先讀取目前伺服器設定；偵測不正確時才手動覆寫。可產生 `config.json`、可匯入的伺服器配置字串，以及 Windows、Linux、macOS 的套用指令。另可產生 Windows x64 ZIP：內含未改寫的官方 MSI 與安裝後自動套用 ID、Relay、API、公開金鑰的啟動器。 |
| Pro 自訂客戶端二進位生成器 | 未提供 | 不會重新編譯、重簽或改變 RustDesk 執行檔的名稱、圖示、套件識別與簽章。若要自管二進位建置，需另設隔離的建置工作者、簽章管理、產物保存與上游 AGPL 原始碼提供流程。 |
| Rendezvous 層 ACL、即時停用、查看／中斷活動連線 | 未提供 | 官方開源 `hbbs`／`hbbr` 不知道本專案的使用者、設備與權限資料，因此無法在實際打洞或中繼連線層阻擋或中斷。 |
| 完整 Pro API scopes 與 CLI 指派 | 部分提供 | 目前 API 權杖用於審計資料的唯讀查詢，未覆蓋 Pro 的完整資源與指派範圍。 |
| Web Client 與 WSS 反向代理 | 未提供 | Docker 已公開 WebSocket 連接埠；若需要瀏覽器遠端控制，仍須另行部署 Web Client 與 TLS／WSS 反向代理設定。 |

## 部署時的選擇

- 需要完整的連線層存取控制、即時中斷、官方簽章的跨平台客戶端或官方 Web Client 時，請評估 RustDesk Server Pro。
- 需要自行掌握資料、以官方公開版客戶端批次套用伺服器設定時，可使用本專案的部署封裝；Windows 使用者可解壓一鍵安裝 ZIP 後執行啟動器。
- 要自行建立用戶端二進位時，請使用 RustDesk 上游原始碼建立獨立的受控建置流程，使用自己的簽章憑證，並遵守其 AGPL 授權與發佈義務；不得宣稱產物帶有官方 Pro 簽章或授權。

# 受管連線與原生安裝檔

> 升級／備份／還原（含受管模式的 COMPOSE_FILES 與建置產物）見 [UPGRADE_BACKUP_RESTORE.md](UPGRADE_BACKUP_RESTORE.md)。

> 授權：受管核心 hbbs/hbbr 為修改自 AGPL-3.0 rustdesk-server 的程式。
> 依 AGPL-3.0 §13，對應原始碼由 API 的合規頁提供：
> `GET /api/compliance`（未登入可存取，經後台網域反代亦可達），
> 內含 patch、上游鎖定 revision、建置腳本與授權全文下載。
> 部署時請確認該路徑可被連線使用者存取，不要以防火牆或反向代理封鎖。


受控端使用本專案建置的 RustDesk 1.5.5。控制端可沿用官方 RustDesk 1.5.5，設定同一組 ID Server、HTTPS API Server 和 hbbs 公開金鑰後登入。受管模式使用 UDP 向 hbbs 註冊並傳送心跳，遠端連線使用 TCP P2P 或受管 hbbr 的 TCP 中繼。Web Client 則經 WSS 反代連入受管核心並強制走中繼，授權規則與原生控制端相同（見下方「Web Client 與 WSS」）。未登入的操作者僅能連到明確勾選訪客存取的設備。

## Docker Compose 測試環境

1. 完成 MySQL 和 hbbs 資料目錄的備份。既有 Compose 部署使用 `data/mysql/` 與 `data/hbbs/`，升級時沿用同一組 MySQL 資料目錄和 `id_ed25519`、`id_ed25519.pub`。在新的隔離環境，可先用一般 Compose 啟動 hbbs 取得這個環境自己的公開金鑰。
2. 在該環境的 `.env` 設定 `ID_SERVER`、`API_SERVER` 和 `HBBS_PUBLIC_KEY`。API Server 使用受控端和控制端都能連到的 HTTPS 網址，TLS 在反向代理終止。將 `RUSTDESK_CORE_TOKEN` 設為獨立隨機值，例如用 `openssl rand -hex 32` 產生。中繼需設定相同的 token 及其實際對外名稱 `RUSTDESK_RELAY_PUBLIC_HOST`。預設 21117 的 DNS 名稱省略埠號，自訂埠使用 `host:port`。
3. 主控台「設定 → 伺服器與部署」填入所有受管 hbbr 的對外位址。單台可用 `RELAY_HOST` 作為預設。API 每 5 秒做 TCP 健康檢查，依序考量設備群組優先區域、兩端地理距離、國別和設定順序。使用城市定位時，將自行取得的資料庫存入主機的 `./data/geoip/GeoLite2-City.mmdb`，再把 `RUSTDESK_GEOIP_CITY_DB` 設為容器內的 `/data/geoip/GeoLite2-City.mmdb`。
4. 在隔離環境啟動新版服務，確認原有管理資料和公開金鑰一致。

   ```sh
   docker compose -f docker-compose.yml -f docker-compose.build.yml -f docker-compose.managed.yml config --quiet
   docker compose -f docker-compose.yml -f docker-compose.build.yml -f docker-compose.managed.yml up -d --build
   ```

## API 全域限流

API 會對登入／SSO、設備上報、一般 API 和受管核心套用記憶體 token bucket。回應超限請求時使用 `429`、`Retry-After` 整數秒和 `{"error":"Too many requests"}` 錯誤信封。`GET /api/admin/security/rate-limit` 需要管理員登入，可查看固定類別拒絕數和目前 bucket 數；日誌只記錄限流類別，不包含 IP、設備識別碼、請求 body 或 token。

Compose 可用 `.env` 調整下列參數；每種限流都有每分鐘補充量與突發容量：

| 類別 | 預設每分鐘 | 預設突發 | 分桶方式 |
|---|---:|---:|---|
| 登入／SSO | 30 | 10 | 來源 IP |
| 上報 IP 總量 | 600 | 200 | 來源 IP；15 台設備每 3 秒上報約 300 次／分鐘，預設留有 2 倍餘裕 |
| 上報設備 | 30 | 10 | IP 上再加 body 的 id/uuid（只在記憶體保存其雜湊） |
| 一般 API | 1,200 | 300 | 來源 IP |
| 受管核心 | 600 | 120 | 來源 IP 前置桶；驗證成功後另按設定 core token 身分計量 |

參數名稱為 `RUSTDESK_RATE_<類別>_PER_MINUTE` 與 `RUSTDESK_RATE_<類別>_BURST`，類別可用 `AUTH`、`REPORT_IP`、`REPORT_DEVICE`、`GENERAL`、`CORE`。`RUSTDESK_RATE_LIMIT_ENABLED` 預設 `true`；緊急回滾可設為 `false` 並重啟 API，會停用路由與簽章後設備限流。若容器使用 `ConnectInfo` 來源資訊，只有列在 `RUSTDESK_TRUSTED_PROXY_CIDRS` 的代理才會採用 `X-Forwarded-For`。一般身份桶最多保存 16,384 個來源／設備鍵，每 256 次請求檢查過期項目；滿載後，每個限流類別使用 65,536 個固定溢位分片，各分片只給一份一般身份配額。身份雜湊碰撞時會共用該分片配額，因此高基數下少數不同身份可能互相影響。首次溢位後會持續使用溢位分片，直到所有分片都閒置滿一小時並由垃圾回收清除；這可避免主表出現空位時把先前溢位身份升成新桶、重置限額。主表與溢位分片都有固定記憶體上限，`/api/admin/security/rate-limit` 會回報目前活躍的溢位桶數。此實作只在單一 API 程序間共享，多副本部署需在入口反向代理設定共享限流或後續改用 Redis／資料庫計數器。

5. 在主控台「活動連線」為受控端的設備 ID 核發一次性票證。票證在 10 分鐘內有效。安裝受控端後，在該設備執行安裝目錄內的程式

   ```sh
   rustdesk --deploy --token <一次性部署票證>
   ```

   macOS 的程式路徑為 `/Applications/RustDesk.app/Contents/MacOS/RustDesk`。Windows 的執行檔名使用安裝包的品牌名稱。核發票證時使用設備目前的 ID。若要以指定的新 ID 部署，可一併使用 `--id <核准的設備 ID>`。

   **首次登記為 trust-on-first-use（R3-N2）**：對從未登記的設備，發票時明確提供的裝置綁定（device_uuid／public_key）是發票者自述，伺服器在首次登記前無信任錨可驗證——發票者本人就是冒名者時，綁定要求擋不住。建議全新設備的首次票證由管理員核發或走線下核准流程。已登記設備不受影響：發票時綁定與紀錄不符即 400，`enroll` 時不符則回 `ID_TAKEN`。

6. 以已授權和未授權帳號各測一次。測試剪貼簿、檔案傳輸和隱私模式的控制角色設定，再分別以 P2P 和中繼建立連線，從「活動連線」中斷且確認審計事件。受控端每 3 秒回報，管理 API 失聯後超過 20 秒會關閉連線。設備清單在受控端回報策略版本後顯示「策略已確認」。設備、帳號、設備群組依這個順序決定策略，停用最高優先策略會停止同步該設備。
7. 測試移除一台受管 hbbr 或讓其 TCP 埠離線。健康狀態更新後，用新工作階段確認剩餘中繼接手。已建立的連線使用原先的路徑。

受管模式負責登入、ACL 和工作階段權限。操作者仍須通過受控端原有的連線核准或密碼驗證。設備角色在登入工作階段時確定，套用新角色時重新連線。設備策略會在策略版本變更時同步設定。參考 [RustDesk 存取控制](https://rustdesk.com/docs/en/self-host/rustdesk-server-pro/permissions/) 及 [控制角色](https://rustdesk.com/docs/en/self-host/rustdesk-server-pro/control-role/)。

### Core token 與來源 IP 信任

`RUSTDESK_CORE_TOKEN` 是 API、受管 hbbs 與 hbbr 共用的內部憑證。請放在部署環境的 Secret 或 `.env`，不要提交到版本庫或寫進日誌。輪替時產生新的隨機值，同步更新三個服務的設定，再於維護時段一起重建 `api`、`hbbs`、`hbbr`；新舊值不一致期間，核心呼叫會被 API 拒絕。

`/api/internal/core/*` 僅供受管核心呼叫。維持 API 的 loopback 綁定，反向代理也不要轉送這些路徑。若未設定 `RUSTDESK_CORE_TOKEN`，核心端點回 403 並記錄設定錯誤；已設定時，憑證驗證成功或失敗都會以結構化服務日誌記錄操作名稱，拒絕事件另記原因，不包含 token。`/api/internal/core/authorize` 的 `source_ip` 依連線型態而定：原生連線使用受管核心看到的操作者 TCP 對端 IP；WebSocket 連線則使用 TLS 反向代理覆寫的 `X-Real-IP` 瀏覽器 IP。核心只有在驗證 WebSocket 代理密鑰、HTTPS 標記與單一 IP 格式後才採用該值，並透過已驗證的 core token 傳給 API；API 以此 IP 套用使用者的 IP 白名單。API 不會獨立驗證這個欄位的來源，而是信任持有 core token 的受管核心如實回報。若核心遭入侵或 token 外洩，攻擊者可能偽造 `source_ip` 繞過操作者 IP 白名單，因此 core token 必須妥善保管，且 core 端點不可公開暴露。不要讓核心從未受信任的代理標頭或瀏覽器欄位取值。白名單拒絕會記錄包含操作者 ID、來源 IP 和明確原因的警告事件；核心授權請求的設備未部署、操作者驗證或政策拒絕，以及成功事件也會記入日誌，包含目標設備、來源 IP 與連線方式；只有能識別操作者時才包含其 ID。資料庫等非授權錯誤依 API 共用錯誤處理記為服務錯誤，不會標成操作者授權拒絕。日誌不包含 token。

可用獨立的 Docker 測試重跑部署、P2P 許可驗簽、中繼資料轉送、中斷指令，以及 WebSocket 授權／偽造標頭拒絕／停用設備拒絕／中繼配對。測試使用兩個內部網路的位址觸發 hbbs 的非區網打洞分支，再於同一測試容器內驗證兩端可用 TCP 雙向傳輸。Windows 和 macOS 桌面端還需執行兩台實機的遠端連線驗收。

```sh
docker compose -p rustdesk-wire-check -f upstream/tests/compose.yaml up --build --exit-code-from wire-check
```

## Web Client 與 WSS

Web Client（瀏覽器主控端）可經 WSS 連入受管核心，登入身分、ACL、停用設備、控制角色、活動連線查看／中斷與審計都與原生控制端走同一套授權路徑；工作階段在「活動連線」標示為 Web。瀏覽器無法打洞，Web 連線一律強制經受管 hbbr 中繼，受控端仍須是已部署的受管受控端。

信任模型（重要）：hbbs／hbbr 本身只講明文 WebSocket，TLS 由反向代理終止。受管核心**只接受**經下列驗證的 WebSocket 連線，任一不符即在 handshake 拒絕（403）：

1. 核心環境變數 `RUSTDESK_MANAGED_WS_SECRET` 已設定且至少 32 字元（hbbs 與 hbbr 相同；未設定時受管 WebSocket 完全關閉，原生連線不受影響）。
2. 反代注入的 `X-Managed-WS-Secret` 標頭與該密鑰相同。反代必須**覆寫**用戶端自帶的同名標頭，不可透傳。
3. 反代注入 `X-Forwarded-Proto: https`，證明用戶端到反代這段是 TLS。
4. 反代注入 `X-Real-IP: <瀏覽器真實 IP>`（單一 IP）。核心只在密鑰驗證通過後才信任這個 IP，並用它做 IP 白名單、審計來源與中繼准入比對；偽造標頭直連核心會因缺密鑰被拒。
5. 可選：設定 `RUSTDESK_MANAGED_WS_ORIGINS`（逗號分隔的完整 Origin，如 `https://desk.example.com`）後，handshake 的 `Origin` 必須完全符合其中一項。

部署要點：

- 不要把明文 21118／21119 發布到網際網路。Compose 受管覆疊已改為只綁 `127.0.0.1`；GKE 受管覆疊已從對外 L4 Service 移除這兩個埠，只保留叢集內 `rustdesk-core-ws`。密鑰驗證是第二道防線，不是公開明文埠的理由。
- 中繼對外名稱（`RUSTDESK_RELAY_PUBLIC_HOST`／主控台中繼清單）須是 Web Client 能以 `wss://<名稱>/ws/relay` 連到的網域，且該網域的反代同樣注入密鑰標頭。
- Web Client 靜態檔自行建置後放進 `web/webclient/`（見 `scripts/fetch-web-client.sh`），由後台網域的 `/web/` 提供；建議改以獨立子網域提供 Web Client 並設定 `RUSTDESK_MANAGED_WS_ORIGINS` 為該 origin，避免 Web Client 的 XSS 面觸及管理後台同源儲存的登入權杖。使用官方公開 Web Client 指向本伺服器時，登入權杖會輸入第三方頁面，務必設定 Origin 白名單並評估風險。
- 密鑰請用密碼學亂數產生（例如 `openssl rand -hex 32`），hbbs、hbbr 與反代共用同一把；輪換時三處同步更新並重啟。核心對授權嘗試有每來源 IP 每分鐘上限（授權 60 次、中繼准入 120 次），大量使用者共用同一 NAT 出口時請留意互相影響。
- 原生用戶端 `allow-websocket=Y` 直連 21118／21119 在受管模式會被拒（沒有密鑰標頭）；原生控制端請用 TCP，受控端維持 UDP 註冊＋TCP 中繼。

Caddy（主機上終止 TLS、核心埠只綁 loopback 時）範例：

```caddyfile
desk.example.com {
    handle_path /ws/id {
        reverse_proxy 127.0.0.1:21118 {
            header_up X-Managed-WS-Secret {$RUSTDESK_MANAGED_WS_SECRET}
            header_up X-Real-IP {remote_host}
            header_up X-Forwarded-Proto https
        }
    }
    handle_path /ws/relay {
        reverse_proxy 127.0.0.1:21119 {
            header_up X-Managed-WS-Secret {$RUSTDESK_MANAGED_WS_SECRET}
            header_up X-Real-IP {remote_host}
            header_up X-Forwarded-Proto https
        }
    }
    handle {
        reverse_proxy 127.0.0.1:8080
    }
}
```

Nginx 終止 TLS 時同理在 `/ws/id`、`/ws/relay` 兩個 location 以 `proxy_set_header` 注入上述三個標頭（密鑰寫入僅 root 可讀的設定片段，不要進版控），並直接連核心的 loopback WS 埠。**不要**經 Compose 內建的 `web` nginx 轉送受管 WebSocket：它會覆寫並清除信任標頭（防用戶端偽造），其 `/ws/*` 路由只供一般模式。受管覆疊同時把 `web` 的 8080 改綁 loopback，後台與 API 只經 TLS 終止層存取。

驗收：以已授權帳號、未授權帳號、未登入訪客各測一次 Web 連線；停用受控設備後 Web 連線須被拒；連線中從「活動連線」中斷並確認審計事件與來源 IP 為瀏覽器真實 IP；直接以 `ws://` 連 21118／21119（無密鑰）須被拒。


## 原生簽署工作站

1. API 配置 `RUSTDESK_BUILD_TOKEN` 與持久化的 `RUSTDESK_ARTIFACT_DIR`（選填 `RUSTDESK_BUILD_RETENTION_DAYS` 保留天數預設 30、`RUSTDESK_BUILD_QUOTA_BYTES` 總容量上限預設 10 GiB）。主控台「用戶端產生器」使用 `client-builds:manage` 權限：送出前預覽品牌與伺服器設定、名稱可覆寫，建置進度與失敗原因即時顯示，可取消／重試／刪除，安裝檔逾期自動清理。每筆工作固定當時的品牌、ID Server、API Server 和 hbbs 公開金鑰。品牌圖示採 PNG，輸入尺寸上限為 2048 × 2048。操作與協定細節見 [CLIENT_BUILDER.md](CLIENT_BUILDER.md)。
2. 對工作站提供專用的 **私有 HTTPS** 入口，將 `/api/internal/client-builds/*` 轉發給 API，支援最多 600 MiB 的串流上傳和最多 300 秒的請求。主控台的公開反向代理封鎖 `/api/internal/`。工作站不需要 `RUSTDESK_CORE_TOKEN`。
3. 準備 Windows x64 或 Apple Silicon 工作站，使用 Python 3.11 以上、Git、Pillow（有品牌 PNG 時）、原生 Rust 和 vcpkg。依鎖定的原始碼準備 vcpkg 相依套件、Flutter SDK、`cargo-expand 1.0.95` 與 `flutter_rust_bridge_codegen 1.80.1`（啟用 `uuid`）。Windows 的 Flutter 3.24.5 需套用上游的下拉選單修補。Mac 工作站需將 GNU sed 放在 PATH 前方，並準備 CocoaPods 和 create-dmg。[鎖定的 RustDesk 上游工作流程](https://github.com/rustdesk/rustdesk/blob/c8fcee54fa301850cbe22190e0c2dc38ba4f67bf/.github/workflows/flutter-build.yml)
4. 依平台配置憑證，從各原生工作站執行 `python3 upstream/build_worker.py`，或用 `--once` 只取一個工作。

| 平台 | SDK | 簽署工作站環境變數 |
| --- | --- | --- |
| Windows x64 MSI | Flutter 3.24.5、VS 2022 Build Tools、Windows SDK SignTool、NuGet、WiX 4 | `RUSTDESK_WINDOWS_SIGN_THUMBPRINT`、`RUSTDESK_WINDOWS_SIGN_TIMESTAMP` |
| macOS Apple Silicon DMG | Flutter 3.44.9、Xcode 與 macOS 27.2 SDK 或更新版本 | `RUSTDESK_MACOS_SIGN_IDENTITY`、`RUSTDESK_MACOS_NOTARY_PROFILE` |

工作站透過 `RUSTDESK_WORKER_URL` 與 `RUSTDESK_BUILD_TOKEN` 取得工作。私鑰保留在工作站的憑證庫或硬體簽署設備。Windows 的 MSI 必須通過 Authenticode 驗證。Mac 只建置一份 `arm64` DMG，支援搭載 M1 或更新晶片、執行 macOS 27.2 以上的 Mac。更新後台時，未完成的 Apple Silicon 工作會改用 27.2，舊版 Mac 成品的下載會關閉。工作站驗證簽章與公證票證後，將安裝檔、雜湊、建置設定、對應原始碼及補丁包成 ZIP。

依[簽章與憑證管理指南](code-signing.md)配置 Authenticode 或 Developer ID，並在交付前驗證成品。指南也包含到期提醒和簽署／公證失敗的處理方式。

Mac 受控端和 iPhone 控制端的首版建置與實機驗收步驟見 [Apple 安裝檔指南](apple-installers.md)。

## GKE 與 Zeabur

- GKE 用 `kubectl kustomize deploy/gke-managed` 產生受管清單。將覆疊中的 `registry.example.com` 三個映像換成這次建置的私有映像。沿用目前的 `rustdesk-data` PVC 及公開金鑰。確認 `rustdesk-config` 提供 `ID_SERVER`、`API_SERVER`、`HBBS_PUBLIC_KEY` 和 `RELAY_SERVER`。從 Secret `rustdesk-managed-secrets` 提供核心 token，可選填工作站 token。現有 GKE 原始清單可繼續用於 OSS 模式。
- Zeabur 依 [受管模式設定](../zeabur/managed.md) 使用私有映像與環境變數。
- GKE 與 Zeabur 範本的 MySQL 皆為 8.4 LTS（8.0 已於 2026 年 4 月 EOL）；既有 8.0 資料卷升級是原地單向、不可降回，升級前先備份。
- API 在啟動時新增資料表和欄位。需要退回 OSS 模式時，保留升級後的 MySQL 備份與原先的 hbbs 金鑰，讓受控端依照驗收前記錄的版本與伺服器位址重新切換。舊版 OSS 環境無法驗證受控端的連線許可。

## 身分與寄信

- 啟用 IP 白名單並透過反向代理提供登入時，請在 API 的 `RUSTDESK_TRUSTED_PROXY_CIDRS` 填入轉送鏈中受信任的代理位址或 CIDR，以逗號分隔。代理須以實際連線來源設定或附加 `X-Forwarded-For`。未設定時，API 使用直接連線的來源位址。
- OIDC 需要 HTTPS discovery、IdP 簽發的 ID token 和回呼 `/api/oauth/callback`。原生用戶端會在瀏覽器完成驗證後取得登入結果。若需要第二因素，可使用 IdP 提供的 MFA 聲明，或帳號已設定的驗證方式。
- LDAP 的 TLS 可用 `ldaps://`，或對 `ldap://` 啟用 StartTLS。搜尋範圍支援整個子樹與單一層級。
- 在主控台「設定 → 通知」選擇 Microsoft 365 SMTP OAuth2，填入租用戶 ID、應用程式 ID、用戶端密碼、寄件地址與 SMTP 帳號。邀請郵件的網址取自 `INVITE_BASE_URL`，預設沿用 `API_SERVER`。Microsoft 365 帳號需要 Exchange Online 的應用程式 SMTP 權限及信箱授權。參考 [RustDesk 的 Microsoft 365 設定](https://rustdesk.com/docs/en/self-host/rustdesk-server-pro/smtp/microsoft-365/)。

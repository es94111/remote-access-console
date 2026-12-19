# RustDesk 管理伺服器（自架版）

以官方開源 RustDesk Server 為連線層，搭配自架 API 與管理後台的部署方案。它不是 RustDesk Server Pro，也不包含官方授權、官方簽章或官方建置服務。

採用 **hbbs／hbbr、自製 Rust API、TypeScript 管理後台與 MySQL**。一般模式使用官方開源映像，受管模式使用本專案建置的 hbbs／hbbr。

[受管模式部署與原生安裝檔](docs/managed-deployment.md)涵蓋連線 ACL、策略、控制角色、活動工作階段和 Windows／macOS 安裝檔。
[Apple 安裝檔指南](docs/apple-installers.md)提供 Mac 受控端和 iPhone TestFlight 控制端的建置與驗收步驟。

## 架構

```
┌─────────┐   rendezvous/打洞    ┌──────────┐
│ RustDesk│────────────────────►│  hbbs    │  (ID/rendezvous, 21115/21116)
│ 用戶端  │       中繼          │  hbbr    │  (中繼, 21117/21119)
│         │────────────────────►│          │
│         │  登入/通訊錄/設備     ┌──────────┐
│         │────────────────────►│  api     │  (自製 Rust API, 21114)
│         │       管理後台       └──────────┘
│ 瀏覽器  │────────────────────►│  web     │  (nginx + React, 8080)
└─────────┘                      └──────────┘
                                        │
                                   ┌────▼─────┐
                                   │  mysql   │  (資料庫)
                                   └──────────┘
```

- **hbbs/hbbr** 負責 ID 註冊、打洞與中繼。受管模式會向 API 確認連線授權。
- **api**：自製 Rust (axum) API 伺服器，處理用戶端登入、通訊錄、設備、管理 API。
- **web**：React + TypeScript 管理後台。
- **mysql**：資料庫。

## 用戶端相容協定

用戶端在「網路」設定中填入 ID 伺服器與 Key。若未明確填 API 伺服器，用戶端會自動從 rendezvous 埠推導（`21116 - 2 = 21114`）。

自製 API 實作的用戶端相容端點（規格來源：鎖定版 rustdesk 用戶端原始碼；
完整清單、上游呼叫點與已知差異見 [docs/API_COMPATIBILITY.md](docs/API_COMPATIBILITY.md)
與 `upstream/api-contract.json`，契約由 CI 測試鎖住）：

| 方法 | 路徑 | 功能 |
|---|---|---|
| GET | `/api/login-options` | OIDC 登入選項（字串陣列；HEAD 為 TLS 探測） |
| POST | `/api/login` | 用戶登入，回 `access_token` + `user`（含 `user.info`） |
| POST | `/api/oidc/auth`、GET `/api/oidc/auth-query` | OIDC native 登入與輪詢 |
| POST | `/api/logout` | 登出 |
| POST | `/api/currentUser` | 目前使用者資訊（頂層即 user 物件） |
| GET/POST | `/api/ab` | legacy 通訊錄（雙重編碼 JSON） |
| POST | `/api/ab/get` | Sciter 版取得通訊錄（雙重編碼 JSON） |
| POST | `/api/ab/settings`、`/api/ab/personal`、`/api/ab/shared/profiles`、`/api/ab/peers`、`/api/ab/tags/{guid}` | 新版通訊錄讀取 |
| POST/PUT/DELETE | `/api/ab/peer/add|update/{guid}`、`/api/ab/peer/{guid}`、`/api/ab/tag/add|rename|update/{guid}`、`/api/ab/tag/{guid}` | 通訊錄聯絡人／標籤寫入（成功回空 body） |
| GET | `/api/peers`、`/api/users?accessible=`、`/api/device-group/accessible` | 群組面板可存取清單 |
| POST | `/api/heartbeat`、`/api/sysinfo`、`/api/sysinfo_ver` | 設備心跳與系統資訊 |
| POST | `/api/switch-grant` | 切換控制方向授權（裝置簽章） |
| POST | `/api/devices/cli`、`/api/devices/deploy` | `--assign`／`--deploy` 裝置指派與部署 |
| POST | `/api/audit/conn` `/file` `/alarm` | 審計上傳（無認證、nonce 去重） |
| GET | `/api/audit/conn/active`、PUT `/api/audit` | 連線審計 guid 查詢與備註更新 |
| POST | `/api/record` | 錄影上傳（本專案自訂認證協定，見 docs/RECORDINGS.md） |

## 快速開始（Docker）

預設會直接 pull 已發布到 Docker Hub 的映像檔（`es94111/rustdesk-api`、`es94111/rustdesk-web`），不需要本機建置：

```bash
# 1. 複製環境變數並修改
cp .env.example .env
#    編輯 .env：設定 ID_SERVER、API_SERVER、RELAY_HOST、JWT_SECRET、ADMIN_PASS 等

# 2. 啟動所有服務（直接 pull 現成映像檔）
docker compose up -d

# 3. 存取管理後台（本機開發）
#    瀏覽器開啟 http://localhost:8080，使用 .env 中的 ADMIN_USER / ADMIN_PASS 登入
```

## 對外存取：TLS 反向代理（Caddy，自動 HTTPS）

api / web 只綁 `127.0.0.1`，不直接對外暴露明文 HTTP（review2-D D-H2）。
對外提供管理後台時，請用下列 Caddy 疊加檔（自動向 Let's Encrypt 申請憑證）：

```bash
cp deploy/compose/Caddyfile.example deploy/compose/Caddyfile
DOMAIN=admin.example.com docker compose -f docker-compose.yml \
  -f deploy/compose/docker-compose.caddy.yml up -d

# 之後以 https://admin.example.com 開啟管理後台
```

前置條件：`DOMAIN` 須為已指向本機的公開網域（DNS A/AAAA 紀錄），且 80/443 埠
可從網際網路連入。流量路徑：瀏覽器 --HTTPS--> Caddy --HTTP--> web:80
（nginx，含 `/api` 反代與 `/ws/id`、`/ws/relay` 的 WSS 反代）。
請勿把 `8080`／`21114` 直接暴露到網際網路，也不要把 Compose 的
`127.0.0.1` 綁定改回 `0.0.0.0` 來「解決」連不上。

升級注意（v0.21.0）：API 改以 uid 65532（nonroot）執行；舊部署升級前請先執行
`sudo chown -R 65532:65532 ./data/geoip ./data/recordings`（受管部署另含
`./data/managed-builds`），否則 GeoIP 更新與錄影寫入會因權限失敗。

首次啟動會自動建表並建立系統管理員。

若要改成用本機原始碼建置（例如修改過 `api`／`web` 程式碼），疊加 `docker-compose.build.yml`：

```bash
docker compose -f docker-compose.yml -f docker-compose.build.yml up -d --build
```

## Google Kubernetes Engine 部署

若要部署到 Google Cloud，請參考 [GKE Autopilot 完整部署教學](docs/GKE_DEPLOYMENT.md)。教學包含固定 IP、RustDesk TCP/UDP Load Balancer、HTTPS 管理後台、Persistent Disk、成本說明、備份與排錯步驟，並可直接使用 `deploy/gke/` 內的 Kubernetes 設定檔。採用此架構時，ID 伺服器、Relay 與 HTTPS API 可以使用同一個網域；設定方式以 GKE 教學為準。

## Docker Compose 用戶端連線設定

1. 開啟 RustDesk 用戶端 → 設定 → 網路。
2. **ID 伺服器**：填你的 hbbs 主機（如 `hbbs.example.com`）。
3. **Key**：填入 hbbs 產生的公鑰（`data/hbbs/id_ed25519.pub`）；只有明確以 `-k ""` 關閉金鑰要求時才留空。
4. **Relay**：可留空（會沿用 ID 伺服器主機）；若另設主機才填 `hbbr.example.com:21117`。
5. API 伺服器：若經 HTTPS 反代，請明確填入完整 URL（如 `https://api.example.com`）；
   未填時預設推導為 `http://<hbbs 主機>:21114`（僅本機／內網可用，對外請勿用明文）。

用戶端首次連線會要求帳號密碼登入（即管理後台建立的使用者），登入後即可同步通訊錄。

## 用戶端配置方式

對應官方文件 [客戶端配置](https://rustdesk.com/docs/zh-tw/self-host/client-configuration/)，本系統支援以下方式讓用戶端連上自架伺服器：

### 1. 手動配置

在用戶端主畫面點 ID 旁的 `[ ⋮ ]` → 網路，解鎖後填入：

- **ID 伺服器**：hbbs 主機（如 `hbbs.example.com`）。
- **Key**：hbbs 公鑰（`data/hbbs/id_ed25519.pub` 內容）。
- **API 伺服器**：預設為 `http://<hbbs 主機>:21114`；若 API 經 HTTPS 反向代理或使用不同主機，需明確填入完整 URL（如 `https://api.example.com`）。
- **Relay**：可留空（自動推導），或填 `hbbr.example.com:21117`。

### 2. 配置字串（剪貼簿匯入 / 命令列 --config）

管理後台「設定 → 自訂用戶端設定」會顯示**配置字串**，兩種用法：

- **剪貼簿匯入**：複製配置字串 → 用戶端「設定 → 網路 → 解鎖 → 匯入伺服器配置」貼上。
- **命令列**：`rustdesk.exe --config "<配置字串>"`（需管理員權限）。

配置字串格式與官方用戶端 `ServerConfig.encode()` 一致（反轉的 base64url JSON，含
`host`/`relay`/`api`/`key`），官方用戶端可直接解析。字串中的 `key` 來自「hbbs 公開金鑰」
設定（或環境變數 `HBBS_PUBLIC_KEY`）；未設定時 `key` 為空，用戶端連線時仍需手動填 Key。

### 3. config.json 放置

「設定 → 自訂用戶端設定」可下載 `config.json`，放到用戶端設定目錄
（Windows：`%APPDATA%\RustDesk\config`；Linux：`~/.config/rustdesk/config`）即可套用。
檔案使用官方用戶端讀取的鍵：`custom-rendezvous-server`、`relay-server`、`api-server`、
`key`、`no-pin`、`custom-app-name`（品牌名）。

### 4. 自動配置（部署）

- **部署 Token**：管理後台「使用者 → 邀請」可建立部署 Token，用戶端以
  `rustdesk --deploy <token>` 註冊並自動套用「部署預設」（通訊錄名稱、標籤、別名、密碼、備註）。
- **命令列**：可在部署腳本中直接呼叫 `rustdesk.exe --config "<配置字串>"` 預先寫入伺服器設定。

### 5. 自訂用戶端設定與部署封裝

管理後台「設定 → 自訂用戶端設定與部署封裝」會在產生時優先讀取目前伺服器的設定；只有偵測結果不正確時，管理員才需要展開手動覆寫。讀取設定、產製封裝與 Windows 安裝包，以及下載 `/api/client-config` 均需 `client-bundle:generate` 權限；原有只有 `settings:view` 的委派角色需由管理員另行授予此權限。非管理員即使持有產製權限，也不能手動覆寫 ID、Relay、API 伺服器或 hbbs key。跨平台部署封裝內容包含：

- `config.json` 與可匯入的伺服器配置字串。
- Windows、Linux、macOS 的設定套用指令。
- 獨立指定的 **ID（hbbs）**、**Relay（hbbr）**、**API** 與 **公開金鑰**；API 經 HTTPS 反向代理時可直接填完整 `https://` URL。
- 選填的用戶端顯示名稱，保留在 `config.json` 與封裝資訊中。

除既有的跨平台 `.tar.gz` 設定封裝外，管理後台也可產生 **Windows x64 一鍵安裝包（.zip）**。ZIP 內含未改寫的官方 RustDesk MSI、`Install-RustDesk.cmd` 與設定腳本；使用者解壓後雙擊 CMD、允許 UAC，即會驗證 MSI 的 SHA-256 與 Authenticode 簽章、安裝 RustDesk、套用 ID／Relay／API／公開金鑰並開啟用戶端。這讓管理員可直接把 ZIP 交給使用者，使用者不必先手動安裝再匯入設定。

Windows 包的官方 MSI 由伺服器在產生時從 RustDesk GitHub Release 取得，並以釘選的 SHA-256 驗證後才放入 ZIP；MSI 位元內容、檔名與官方簽章皆不會被修改或重簽。它不設定固定遠端密碼、部署 Token 或其他帳密，也不是 RustDesk Server Pro 的二進位「自定義客戶端生成器」。ARM64 與真正單一、自行簽署的 EXE／MSI 需另建受控 Windows 建置與簽章流程。

### 6. 與 RustDesk Server Pro 的功能對照

部署方式、支援的功能與限制詳見[功能對照表](docs/PRO_FEATURE_GAPS.md)。

| 類別 | 本專案狀態 |
|---|---|
| 管理後台、帳號整合、通訊錄、設備與審計 | 已提供 |
| 即時中繼選擇、策略、控制角色、連線 ACL 與活動連線中斷 | 受管模式支援 |
| 有權限範圍與效期的 API 權杖、CLI 指派 | 支援列出的設備、審計與管理操作 |
| 自訂原生安裝檔 | 受管工作站可建置 Windows x64 MSI 和 Apple Silicon DMG，使用自己的簽章憑證 |
| 瀏覽器 Web Client／WSS | 一般模式可另行配置 Web Client 與反向代理 |

## 本機開發

### API 伺服器 (Rust)

```bash
# 需本機 MySQL（或用 docker 起一個測試庫）
cd api
export DATABASE_URL="mysql://user:pass@localhost:3306/rustdesk"
export JWT_SECRET="dev"
cargo run
```

### 整合測試

```bash
# 起測試 MySQL
docker run -d --name rustdesk-test-mysql -e MYSQL_ROOT_PASSWORD=testroot \
  -e MYSQL_DATABASE=rustdesk_test -e MYSQL_USER=test -e MYSQL_PASSWORD=testpass \
  -p 127.0.0.1:3307:3306 mysql:8.4.13.1

# 跑測試（會自動建表、清空、重種管理員）
cd api
export TEST_DATABASE_URL="mysql://test:testpass@127.0.0.1:3307/rustdesk_test"
cargo test --locked -- --test-threads=1
cargo test --locked --lib -- --ignored --test-threads=1
```

### 管理後台 (TypeScript)

```bash
cd web
npm ci
npm run dev   # 開發伺服器 :3000，會代理 /api 到 :21114
npm run build # 產出 dist/
```

## 環境變數

| 變數 | 預設 | 說明 |
|---|---|---|
| `DATABASE_URL` | - | MySQL 連線字串（sqlx 格式） |
| `JWT_SECRET` | 無預設，必填 | JWT 簽署密鑰（請用 `openssl rand -hex 32` 產生至少 32 字元隨機字串） |
| `ADMIN_USER` | admin | 首次啟動建立的管理員帳號 |
| `ADMIN_PASS` | 無預設，必填 | 首次啟動建立的管理員密碼（請設足夠長度的強密碼） |
| `LISTEN_ADDR` | 0.0.0.0:21114 | API 監聽位址 |
| `CORS_ORIGIN` | （空）不開放跨來源 | 允許的 CORS 來源；需跨來源時填單一 origin |
| `OIDC_REDIRECT_URI` | /api/oauth/callback | OIDC 回呼位址；生產環境請設定為 IdP 已登記的完整 HTTPS URL |
| `SAML_REDIRECT_URI` | /api/saml/acs | SAML ACS 回呼位址；生產環境請設定為 IdP 已登記的完整 HTTPS URL |
| `LDAP_URL` | - | LDAP/Active Directory 連線位址（後台未設定時作為 fallback） |
| `LDAP_BIND_DN` | - | LDAP 搜尋服務帳號 DN（後台未設定時作為 fallback） |
| `LDAP_BIND_PASSWORD` | - | LDAP 搜尋服務帳號密碼（後台未設定時作為 fallback） |
| `LDAP_USER_BASE` | - | LDAP 使用者搜尋基準（後台未設定時作為 fallback） |
| `LDAP_USER_FILTER` | (uid={}) | LDAP 使用者篩選器（後台未設定時作為 fallback） |
| `LDAP_DISPLAY_NAME_ATTR` | cn | LDAP 顯示名稱屬性（後台未設定時作為 fallback） |
| `ID_SERVER` | - | 用戶端連線用的 ID／rendezvous（hbbs）主機；未設時沿用 `RELAY_HOST` |
| `API_SERVER` | - | 用戶端連線用的完整 API URL；未設時從 ID 主機推導 `http://<host>:21114` |
| `RELAY_HOST` | - | 單一 Relay（hbbr）主機 fallback |
| `RELAY_SERVERS` | - | 中繼伺服器清單（JSON 陣列，後台未設定時作為 fallback） |
| `HBBS_PUBLIC_KEY` | - | hbbs 公開金鑰（`data/hbbs/id_ed25519.pub` 內容，後台未設定時作為 fallback；寫入 config.json 與配置字串） |
| `MAXMIND_LICENSE_KEY` | - | MaxMind 免費 license key；未設則用 DB-IP 免費庫（地理位置 relay 用） |
| `GEOIP_DB_PATH` | /data/geoip/GeoLite2-Country.mmdb | GeoIP mmdb 路徑（容器內） |
| `RUSTDESK_RECORDING_DIR` | /data/recordings | 工作階段錄影儲存目錄（容器內絕對路徑；功能預設關閉，於後台啟用，見 docs/RECORDINGS.md） |
| `GEOIP_SOURCE` | auto | GeoIP 來源：auto / maxmind / dbip |
| `SMTP_PROVIDER` | smtp | 寄信提供者（smtp/zeabur） |
| `ZEABUR_API_KEY` | - | Zeabur Email API 金鑰（後台未設定時作為 fallback） |
| `ZEABUR_FROM` | - | Zeabur 寄件人（已驗證網域，後台未設定時作為 fallback） |

## 測試

- **單元／契約測試**：密碼 hash、JWT、SAML 驗簽、錄影格式，以及 API 相容契約（manifest 端點路由、授權邊界、錯誤信封；`cargo test --lib`）。
- **整合測試**：登入、通訊錄往返、管理 CRUD、錯誤信封、禁用阻擋登入、用戶端相容端點形狀（`cargo test --test api_test`）。
- **上游變化偵測**：`python3 scripts/check-upstream-api.py <upstream-checkout>` 比對新上游呼叫點與契約清單（CI 跑其 `--self-test`）。
- GitHub Actions 在隔離 MySQL 執行整合測試，並執行 Rust 格式檢查、Clippy、Web 型別檢查、建置及 `cargo audit`、`npm audit`。每支 PR 也會建置 API 與 Web 映像，並在隔離 Compose 環境驗證受管核心連線。Trivy 掃描三個實際建置的映像，檢查有修補版的高風險與重大漏洞。
- Dependabot 每日提出依賴更新 PR，minor 與 patch 更新符合合併條件後會自動合併。

## 安全

- 密碼用 argon2id hash。
- JWT 簽署（Bearer token）。
- 管理端點要求管理員權限。
- 用戶端 API 錯誤統一 `{"error": "..."}` 信封。
- **生產部署請務必**：更改 `JWT_SECRET`、`ADMIN_PASS`、資料庫密碼，並為管理後台/API 設定 TLS。

## 核心管理功能

本專案補齊了 Server Pro 的部分核心管理功能：

### 角色權限強制（Admin Roles）

非管理員可被指派「管理角色」，依角色權限看到對應的後台頁面與端點。管理員一律全權限。

- 在「管理角色」頁以分類勾選方式建立或編輯角色權限。
- 在「使用者」頁指派角色給使用者。
- 非管理員登入後台後，側欄只顯示其有權限的頁面；無權限的 API 呼叫回 `403`。

常用權限鍵：`dashboard:view`、`users:list`、`users:create`、`users:delete`、`users:enable_disable`、`users:update_group`、`users:update_role`、`users:force_logout`、`users:manage_2fa`、`users:edit`、`users:invite`、`users:assign_control_role`、`devices:list`、`devices:delete`、`devices:enable_disable`、`devices:update_group`、`logs:view`、`audits:export`、`api-tokens:manage`、`ab:list`、`ab:share`、`groups:list`、`groups:create`、`groups:delete`、`groups:update`、`roles:list`、`roles:create`、`roles:update`、`roles:delete`、`strategies:list`、`strategies:create`、`strategies:update`、`strategies:delete`、`control-roles:list`、`control-roles:edit`、`oidc:view`、`oidc:update`、`saml:view`、`saml:update`、`ldap:view`、`ldap:update`、`alerts:manage`、`settings:view`、`settings:update`、`client-bundle:generate`。

品牌、Relay 清單、GeoIP 更新及 hbbs 公開金鑰的變更只允許真管理員執行；`settings:update` 或 `settings:relay_geo` 等委派權限不會繞過這項限制。

### 強制登出

管理員可在「使用者」頁對任一使用者按「強制登出」，遞增其 `token_version`，使該使用者所有已簽發的 JWT 立即失效。

### IP 白名單

管理員可在「使用者」頁設定使用者的 IP 白名單（逗號分隔 IP/CIDR，如 `192.168.1.0/24,10.0.0.5`）。白名單外的 IP 登入會被拒絕並寫入 alarm 日誌。

### 審計日誌輪替

「設定」頁可設定審計日誌保留天數（預設 90 天）。背景任務每小時刪除超過保留天數的日誌，避免資料庫無限成長。

### 2FA 備用碼

使用者啟用 2FA 後，管理員可在「使用者」頁為其產生**備用碼**（8 組一次性碼）。當使用者無法使用驗證器 App 時，可用備用碼登入；每個備用碼只能用一次。

### TOTP 強制

「設定」頁可強制所有使用者啟用 2FA。開啟後，未啟用 2FA 的使用者將無法登入。

### 使用者邀請

管理員可在「邀請」頁建立邀請連結，指定受邀者名稱/Email/角色/群組/管理員權限。受邀者用連結自助註冊，邀請具到期時間（預設 7 天）、單次有效、可撤銷。

### Email 登入驗證

設定 SMTP 後，適用的帳號可用 Email 驗證碼登入。驗證碼在 5 分鐘內可使用一次。帳號已啟用兩步驟驗證，或管理員強制使用 TOTP 時，請以帳密流程登入並依提示驗證。

### OIDC / SSO 與 LDAP / Active Directory

「設定」頁可設定 OIDC 身分供應商與 LDAP/Active Directory。OIDC 提供瀏覽器 SSO 登入；LDAP 會在本機密碼驗證失敗後嘗試企業目錄驗證，首次登入可自動建立使用者。兩者的密鑰與服務帳號密碼都不會回傳到後台介面。

### 策略與控制角色

「策略」頁可將設定組合指派給使用者、設備或設備群組。「控制角色」頁可將鍵盤、剪貼簿、檔案傳輸等操作權限指派給使用者。[受管模式](docs/managed-deployment.md)會將設定同步至已部署的受控端，並在連線時執行控制角色權限。一般模式會保存這些管理設定。

### 審計匯出、連線備註與 API Token

審計日誌可依類型匯出 CSV，連線紀錄可直接編輯備註。管理員可為 API 權杖設定權限範圍與效期，供審計查詢、CLI 指派及受管部署等操作使用。系統在建立時顯示一次明文，資料庫保存雜湊，權杖可隨時撤銷。

**使用方式**：呼叫 `GET /api/audits/query?kind=conn&limit=50` 並在 Header 帶 `X-API-Token: <明文 token>`。Token 一律經 Header 傳遞，**不要放在 URL query string**，以免洩漏到 Web server access log、瀏覽器歷史或 Referrer。

**安全說明**：審計上傳端點（`/api/audit/conn|file|alarm|console`）與設備心跳端點（`/api/heartbeat`、`/api/sysinfo`）刻意不做 JWT 驗證，以相容官方用戶端由背景服務無 token 上傳的協定。未認證上報的 ID 會先彙整到待核准 sightings，不會直接建立設備；管理員可由 `GET /api/admin/device-sightings` 檢視，再以 `POST /api/admin/device-sightings/{guid}/approve` 核准。已知設備若回報 UUID 不符，預設 `uuid_binding_enforce=true` 會隔離且不更新設備；設為 `false` 時會記錄告警並允許更新名稱、OS、平台與在線時間，但不會重綁可信 UUID，也不會覆寫觀測到的 TCP IP。此開關不會放寬登入時的設備擁有者搶占防護。

待核准 sightings 有保留上限：每個上報來源 IP 最多 1,000 個活躍 GUID，全表最多 10,000 列。超過上限的新 GUID 會靜默略過以維持舊版用戶端相容；30 日內同一 GUID 與來源 IP 的既有列仍會聚合更新。超過 30 日的舊 pair 會在配額鎖內清除，再重新檢查名額。每次收到新 GUID 時，系統最多清除 1,000 列過期紀錄；積存更多時會隨後續新上報逐批清理。

審計資料另有 `trust_level` 與 `reporter_ip`：`unverified` 是未驗證用戶端上報，`managed_signed` 是受管端 Ed25519 簽章事件，`authenticated` 是經驗證的請求或可信後端內部維護操作，`quarantined` 是隔離中的事件。`reporter_ip` 由 API 根據 TCP 連線與設定的受信任代理鏈推導；`source_ip` 則是事件 body 中由用戶端宣稱的 IP，不能當作真實上報來源。管理端審計清單、API Token 查詢及 CSV 匯出會提供這些欄位，並可用 `?trust_level=unverified` 篩選；儀表板統計與近期活動預設排除 `quarantined`。舊資料升級後以 `unverified` 標記，`reporter_ip` 保持空值。

### 主控台日誌與個人日誌範圍

Web 主控台的管理操作（使用者/設備/群組/角色/策略/2FA/通訊錄/設定變更等）會寫入「主控台」審計日誌。非管理員只能看到與自己相關的日誌（自己擁有的設備、自己執行的操作），管理員可看到全部。

### 通訊錄回收站與部署預設

從管理後台刪除的通訊錄聯絡人會先移到回收站，可還原或永久刪除。部署預設可指定通訊錄名稱、標籤、裝置別名、連線密碼與備註，透過部署端點註冊的新裝置會自動套用。

### 通訊錄密碼與權限優先序

共享通訊錄可設定**通訊錄級密碼**，個別聯絡人可另設**設備級密碼**（優先於通訊錄級）。使用者從共享通訊錄連線時會自動套用密碼。共享權限遵循官方優先序：**個人 > 群組 > 所有人**。

### 設備群組存取權限

可為指定使用者或使用者群組設定對特定設備群組的存取規則。設備群組與跨群組規則都可提供存取許可，但許可的效果取決於部署模式：

- **Lite（一般）**：規則決定用戶端可見的設備清單，不會限制開源核心的連線。停用設備會更新狀態及清單，不會中斷或封鎖實際連線。管理台可儲存及指派策略、控制角色，但一般模式不會透過受管核心下發或執行。
- **Managed（受管）**：受管核心已接通且目標設備已部署時，存取規則可在連線層檢查；設備端同意或密碼驗證仍然需要。受控端也可取得策略並在受管連線中套用控制角色。詳見[受管模式部署指南](docs/managed-deployment.md)。
- **Compat（相容）**：目前未提供。

### 2FA 過期狀態

2FA 有 3 種狀態：未啟用、已啟用、**已過期**（密鑰超過 180 天未更新）。過期後仍可正常使用，但建議重新啟用以更新密鑰。

### 策略複製與自訂用戶端設定

策略可一鍵複製（含設定，不含指派）。「設定」頁可下載 `config.json`，套用到 RustDesk 用戶端即可連線，不必手動填寫 ID 伺服器 / Relay。

### 其他安全開關

「設定」頁可限制只有管理員能檢視日誌、停用用戶端取得可存取裝置清單，並控制非管理員是否能跨群組共享通訊錄。

### 登入策略

「設定」頁可設定密碼最小長度、是否需特殊字元、以及 5 分鐘內最大失敗登入次數（超過則暫時鎖定）。

### 寄信（SMTP / Zeabur Email）

「設定」頁可設定寄信方式：
- **SMTP**：主機/埠/帳號/密碼/寄件人。
- **Zeabur Email**：以 Zeabur 的 REST API 寄信（需在 Zeabur 建立 API 金鑰並驗證寄件網域），不需自行架設 SMTP。

寄出的信件會留下紀錄（「寄信紀錄」卡片），Zeabur 提供者可查詢每封信的即時寄送狀態。Email 登入驗證碼與系統通知皆使用此設定，並可測試寄信。亦可用環境變數設定。

### 中繼伺服器設定

「設定」頁可管理一台或多台**中繼伺服器**（主機、連接埠、備註與區域），並自動產生給 hbbs 使用的 `-r` 啟動參數（如 `hbbs -r relay1.example.com,relay2.example.com:21118`）。

#### 中繼區域選擇

一般模式可在「自訂用戶端設定」下載時依下列優先序挑選中繼，寫入 `config.json`。受管模式在建立新連線時選擇可用的中繼，支援設備群組、地理距離與健康檢查。 [受管部署指南](docs/managed-deployment.md)

1. **設備群組綁定的區域**：設備群組可設定「中繼區域」標籤（ISO 國碼如 `TW`/`JP`/`US`），該群組設備下載設定時固定用同區域的中繼。
2. **設備公網 IP 的 GeoIP 國碼**：群組未綁定區域時，以設備心跳記錄的來源 IP 經 GeoIP 查國碼，比對中繼區域挑出最近的一台。
3. **fallback**：以上都無命中時沿用第一台中繼（與舊行為一致）。

GeoIP 庫由 API 容器啟動時自動下載、每週更新：

- 有設定 `MAXMIND_LICENSE_KEY` → 使用 **MaxMind GeoLite2-Country**（需免費註冊）。
- 未設定 key → 自動 fallback 到 **DB-IP lite**（CC-BY 授權、免註冊）。若網路的 DNS／廣告攔截封鎖 `download.db-ip.com`，請 allowlist 該網域，或改用 MaxMind。
- Docker Compose 會把資料庫保存在主機的 `data/geoip`；正常更新或重建 **API** 容器會重用既有檔案，更新 Web 不會影響此資料。API 只有在資料不存在或已超過一週時才會下載更新；更新部署檔時請保留此目錄。
- 庫未就緒時降級為「僅用群組手動指派」，功能不會中斷。

「設定 → 中繼伺服器」卡片可查看 GeoIP 庫來源、天齡並手動更新；下載完成後會先驗證資料庫再替換現有資料，更新失敗不影響已在使用的資料庫。「設備群組」頁可設定各群組的中繼區域。

> 一般模式已安裝的用戶端可重新套用 `config.json` 更新中繼設定。

### SAML 2.0 SSO

「設定」頁可設定 SAML 2.0 身分供應商（Azure AD / Okta / Keycloak 等），在既有 OIDC 旁另開 SAML 登入分支。採 SP-initiated：點「SAML 登入」會產生 AuthnRequest 並重導到 IdP 的 SSO URL，IdP 回呼 `/api/saml/acs` 時以設定的 IdP 公鑰驗證 XMLDSig 簽章後才解析 NameID/email 找/建使用者。**安全關鍵**：未驗簽或驗簽失敗一律拒絕登入；部署時務必以真實 IdP 實測簽章驗證（完整 XMLDSig C14N 此處為務簡版，多數 IdP 可通過）。

### 自訂品牌（白標）

「設定」頁可設定應用名稱、Logo（圖片 data URI，≤ 100KB）、主題色與登入頁副標題，套用到登入頁、管理主控台側邊欄、`config.json` 的 `custom-app-name` 與通知信件標題。登入頁與主控台啟動時讀取公開端點 `/api/branding`，即時套用。

### 告警通知（Webhook + Email）

「告警規則」頁可建立規則：指定警報類型（`*` 全部或逗號分隔 `alarm_0,alarm_1`）、最低嚴重度、Webhook URL 與 Email 收件人。設備觸發 `alarm` 審計事件時，系統以 `tokio::spawn` fire-and-forget 方式查命中規則並寄信或 POST webhook，不阻擋審計上傳；同一設備同一類型 5 分鐘內只通知一次（記憶體去重，重啟歸零）。

### 設備連線歷史

設備清單每列新增「歷史」按鈕，點擊後顯示該設備的連線、檔案、警報審計紀錄時間軸（依時間倒序）。

### 時區顯示

「設定 → 外觀與系統 → 時區顯示」可選擇顯示時區（IANA 名稱，如 `Asia/Taipei`）。選擇後，主控台各頁的日期時間（儀表板近期活動、審計日誌、設備最後上線與連線歷史、寄信紀錄、API Token）都會換算到該時區顯示；偏好跟隨登入帳號儲存於伺服器，換瀏覽器登入也套用。未設定（或選擇「使用瀏覽器預設」）時依瀏覽器本機時區顯示。

### 用戶端指令列管理（--assign / --deploy）

對應官方 `rustdesk.exe --assign` 與 `--deploy` 指令列管理：

- **`--assign`**：`rustdesk.exe --assign --token <API Token> --user_name <name> --strategy_name <name> --address_book_name <name> [--address_book_tag/--alias/--password/--note] --device_group_name <name> --note <note> --device_username <user> --device_name <name>`。伺服器端 `/api/devices/cli` 接受 **API Token**（Bearer）或使用者 JWT，依參數指派使用者/策略/設備群組/通訊錄並更新設備欄位。
- **`--deploy`**：`rustdesk.exe --deploy --token <API Token> [--id <new-id>]`。伺服器端 `/api/devices/deploy` 依「設定 → 其他 → 新設備需部署」開關回覆 `OK` / `NOT_ENABLED` / `INVALID_INPUT` / `ID_TAKEN`，成功時套用部署預設（通訊錄/標籤/別名/密碼/備註）。

### 管理角色三型態（Global / Individual / Group Scoped）

管理角色支援官方三種型態：

- **全域（Global）**：可管理所有資源。
- **個人（Individual）**：只能管理自己的設備與日誌。
- **群組範圍（Group Scoped）**：只能管理所選使用者群組內的使用者、所選設備群組 + 所選使用者群組成員的設備，以及（若勾選）未指派設備。

一位使用者可指派**多個**管理角色，權限取聯集。使用者清單、設備清單與審計日誌會依角色範圍過濾。

### 設備搜尋與批次指派

- 設備清單新增搜尋框，支援 `%` 萬用字元（如 `%server%`、`srch-100%`），依名稱或設備 ID 過濾。
- 使用者頁「操作 → 指派設備」可批次勾選設備指派給該使用者（對應官方 Users 頁「More → Assign Devices」）。

### 主控台 Email 登入驗證（2FA）

使用者頁可為已驗證 Email 的使用者啟用「Email 登入驗證」。啟用後，該使用者登入主控台時需輸入寄到 Email 的 6 位驗證碼（5 分鐘內有效）。TOTP 啟用後此設定不作用（TOTP 優先）。

### WebSocket 與 Web 用戶端自架

- **WebSocket 反代**：`web/nginx.conf` 已加入 `/ws/id → hbbs:21118` 與 `/ws/relay → hbbr:21119` 的 WebSocket 反代（含 Upgrade headers），讓 Web 用戶端與自訂用戶端（`allow-websocket=Y`）可經 WSS 連線。GKE 部署由 `admin-edge`（Caddy）直接反代 `/ws/id`、`/ws/relay` 到 `rustdesk-core-ws`。受管模式下 Web Client 走同一套 ACL／停用／審計／中斷，須由 TLS 終止反代注入 `RUSTDESK_MANAGED_WS_SECRET`，見[受管模式部署指南](docs/managed-deployment.md)。
- **Web 用戶端自架（/web）**：`web/nginx.conf` 已加入 `/web/` 路由。執行 `scripts/fetch-web-client.sh` 從 rustdesk 原始碼建置 Web 用戶端並放到 `web/webclient/`，重新建置 web 映像後，瀏覽器可經 `https://<domain>/web` 使用瀏覽器版 RustDesk。

### 設定備份 / 還原

「設定 → 設定備份」可一鍵下載所有「設定層」（settings、管理角色、策略、控制角色、告警規則）為 JSON 附件；還原採冪等 upsert，不刪既有資料，不含使用者/設備/通訊錄等業務資料。建議升級前先下載備份。

完整升級、備份、還原與遷移主機程序（MySQL、hbbs 金鑰、密鑰設定、錄影與建置產物，含 Compose 備份/還原腳本與 CI 演練）見[升級、備份、還原與遷移指南](docs/UPGRADE_BACKUP_RESTORE.md)。

### Health check

公開端點 `GET /api/health` 回傳 `{ status, db, version }`（檢查 DB `SELECT 1`），供 Docker `HEALTHCHECK` 與負載平衡器探活使用，不需登入。

API 映像使用精簡的 Debian 13 執行環境。可執行 `docker compose exec api rustdesk-api healthcheck` 查看容器內的健康檢查結果。舊版 Compose 的本機 `wget` 探活指令仍相容。

## 連線與部署模式

- **一般模式**使用官方 OSS hbbs／hbbr 處理連線流量，管理 API 負責登入、通訊錄、設備與後台管理。若需要瀏覽器控制，可自行建置 Web Client 並透過 `/web/` 和 WebSocket 反向代理連線。
- **受管模式**搭配本專案的 hbbs／hbbr 和已部署的受控端，可在連線過程執行 ACL、策略同步、控制角色及管理端中斷。[受管部署指南](docs/managed-deployment.md)

## 授權

本專案為非官方自架專案，未獲 RustDesk / Purslane Tech Pte. Ltd. 背書；
RustDesk 為其商標。管理功能為自行重新實作，不使用 RustDesk Server Pro
的程式碼或授權。

- 自有程式碼保留一切權利，見 [LICENSE](LICENSE)。
- RustDesk 用戶端、rustdesk-server、hbb_common 為 AGPL-3.0 元件；
  本專案的修改（`upstream/patches/`）同樣依 AGPL-3.0 提供。
  第三方元件清單見 [NOTICE](NOTICE)。
- 依 AGPL-3.0 §13，受管核心與自訂用戶端的對應原始碼可由後台合規頁
  下載：`GET /api/compliance`（未登入可存取，含原始碼 ZIP 與授權全文）。

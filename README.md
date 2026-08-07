# RustDesk Server Pro（自架版）

自架一套模仿 RustDesk Server Pro 的伺服器，供個人使用（無授權機制，視為免費版）。

採用**官方 hbbs/hbbr + 自製 Rust API 伺服器 + TypeScript 管理後台 + MySQL** 的架構。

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

- **hbbs/hbbr**：官方鏡像，只做 ID 註冊、rendezvous、打洞、中繼。完全不知道使用者/通訊錄/token。
- **api**：自製 Rust (axum) API 伺服器，處理用戶端登入、通訊錄、設備、管理 API。
- **web**：React + TypeScript 管理後台。
- **mysql**：資料庫。

## 用戶端相容協定

用戶端在「網路」設定中填入 ID 伺服器與 Key。若未明確填 API 伺服器，用戶端會自動從 rendezvous 埠推導（`21116 - 2 = 21114`）。

自製 API 實作的精確端點（規格來源：rustdesk 用戶端原始碼）：

| 方法 | 路徑 | 功能 |
|---|---|---|
| POST | `/api/login` | 用戶登入，回 `access_token` + `user` |
| POST | `/api/logout` | 登出 |
| POST | `/api/currentUser` | 目前使用者資訊 |
| POST | `/api/ab/get` | 取得通訊錄（雙重編碼 JSON） |
| POST | `/api/ab` | 儲存通訊錄 |
| POST | `/api/heartbeat` | 設備心跳 |
| POST | `/api/sysinfo` | 設備系統資訊 |
| POST | `/api/audit/conn` `/file` | 審計上傳 |

## 快速開始（Docker）

預設會直接 pull 已發布到 Docker Hub 的映像檔（`es94111/rustdesk-api`、`es94111/rustdesk-web`），不需要本機建置：

```bash
# 1. 複製環境變數並修改
cp .env.example .env
#    編輯 .env：設定 RELAY_HOST、JWT_SECRET、ADMIN_PASS 等

# 2. 啟動所有服務（直接 pull 現成映像檔）
docker compose up -d

# 3. 存取管理後台
#    瀏覽器開啟 http://<主機>:8080
#    使用 .env 中的 ADMIN_USER / ADMIN_PASS 登入
```

首次啟動會自動建表並建立系統管理員。

若要改成用本機原始碼建置（例如修改過 `api`／`web` 程式碼），疊加 `docker-compose.build.yml`：

```bash
docker compose -f docker-compose.yml -f docker-compose.build.yml up -d --build
```

## 用戶端連線設定

1. 開啟 RustDesk 用戶端 → 設定 → 網路。
2. **ID 伺服器**：填你的 hbbs 主機（如 `hbbs.example.com`）。
3. **Key**：若 `-k _` 則留空；否則填 hbbs 產生的公鑰。
4. **Relay**：`hbbr.example.com`。
5. API 伺服器會自動推導為 `http://hbbs.example.com:21114`。

用戶端首次連線會要求帳號密碼登入（即管理後台建立的使用者），登入後即可同步通訊錄。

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
  -p 3307:3306 mysql:8

# 跑測試（會自動建表、清空、重種管理員）
cd api
TEST_DATABASE_URL="mysql://test:testpass@127.0.0.1:3307/rustdesk_test" \
  cargo test -- --test-threads=1
```

### 管理後台 (TypeScript)

```bash
cd web
npm install
npm run dev   # 開發伺服器 :3000，會代理 /api 到 :21114
npm run build # 產出 dist/
```

## 環境變數

| 變數 | 預設 | 說明 |
|---|---|---|
| `DATABASE_URL` | - | MySQL 連線字串（sqlx 格式） |
| `JWT_SECRET` | change-me | JWT 簽署密鑰，**生產務必更改** |
| `ADMIN_USER` | admin | 首次啟動建立的管理員帳號 |
| `ADMIN_PASS` | admin123 | 首次啟動建立的管理員密碼 |
| `LISTEN_ADDR` | 0.0.0.0:21114 | API 監聽位址 |
| `CORS_ORIGIN` | * | 允許的 CORS 來源 |
| `RELAY_HOST` | - | 中繼主機（給 hbbs 用） |

## 測試

- **單元測試**：Rust 密碼 hash、JWT 簽發/驗證（`cargo test --lib`）。
- **整合測試**：登入、通訊錄往返、管理 CRUD、錯誤信封、禁用阻擋登入（`cargo test --test api_test`）。
- **CI**：GitHub Actions 跑 `cargo test` + `clippy` + `fmt` + `npm build`。

## 安全

- 密碼用 argon2id hash。
- JWT 簽署（Bearer token）。
- 管理端點要求管理員權限。
- 用戶端 API 錯誤統一 `{"error": "..."}` 信封。
- **生產部署請務必**：更改 `JWT_SECRET`、`ADMIN_PASS`、資料庫密碼，並為管理後台/API 設定 TLS。

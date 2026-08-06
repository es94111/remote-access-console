# RustDesk Server Pro（自架版）— 實作計畫

## 1. 目標與架構

自架一套模仿 RustDesk Server Pro 的伺服器，供個人使用（無授權機制）。

**架構（已確認）：**
- **官方 hbbs/hbbr**（Docker 鏡像 `rustdesk/rustdesk-server`）— 負責 ID 註冊、rendezvous、打洞、中繼。**完全不知道使用者/通訊錄/token**。
- **自製 Rust API 伺服器**（本專案核心）— 負責用戶端登入、通訊錄、設備、管理後台 API。監聽 **21114**。
- **TypeScript 管理後台**（Vite + React）— 呼叫管理 API。
- **MySQL** — 資料庫。

**關鍵事實（研究確認）：**
- 官方 API 伺服器是閉源的；**用戶端原始碼就是權威協定規格**。
- 用戶端自動從 rendezvous 埠推導 API 位址：`rendezvous_port - 2 = 21114`。hbbs 不傳 API URL。
- 用戶端同時連兩處：API(21114) 管帳號/通訊錄，hbbs(21116) 管 rendezvous。

## 2. 目錄結構

```
RustDesk _Server/
├── PLAN.md
├── README.md
├── docker-compose.yml          # 編排 hbbs/hbbr/api/web/mysql
├── .env.example
├── api/                        # Rust API 伺服器
│   ├── Cargo.toml
│   ├── Dockerfile
│   ├── migrations/             # sqlx 遷移 (MySQL)
│   ├── src/
│   │   ├── main.rs             # 啟動、路由掛載
│   │   ├── config.rs           # 環境變數設定
│   │   ├── db.rs               # sqlx 連線池
│   │   ├── auth.rs             # JWT 簽發/驗證、密碼 hash
│   │   ├── error.rs            # 統一錯誤 → {error: "..."} 信封
│   │   ├── routes/
│   │   │   ├── mod.rs
│   │   │   ├── client.rs       # 用戶端相容端點 (login/ab/currentUser/...)
│   │   │   ├── admin_users.rs  # 管理: 使用者
│   │   │   ├── admin_devices.rs# 管理: 設備
│   │   │   ├── admin_audits.rs # 管理: 審計日誌
│   │   │   └── admin_ab.rs     # 管理: 通訊錄
│   │   └── models.rs           # 資料結構
│   └── tests/                  # 整合測試
├── web/                        # TypeScript 管理後台
│   ├── package.json
│   ├── vite.config.ts
│   ├── Dockerfile
│   ├── index.html
│   └── src/
│       ├── main.tsx
│       ├── api.ts              # 管理 API client
│       ├── App.tsx
│       └── pages/              # 登入/使用者/設備/通訊錄/日誌
└── scripts/
    └── dev-up.sh               # 一鍵啟動開發環境
```

## 3. 資料庫 Schema（MySQL）

| 表 | 欄位（重點） |
|---|---|
| `users` | id, guid, name(唯一), password_hash, email, display_name, avatar, note, is_admin, status(0禁用/1正常/-1未驗證), created_at |
| `devices` | id, guid, name, owner_user_id, os, platform, last_online, note, status |
| `address_books` | id, guid, owner_user_id, name, note, is_shared, password |
| `peers` | id, ab_id, peer_id, alias, username, hostname, platform, tags(JSON), note |
| `tags` | id, ab_id, name, color |
| `audit_logs` | id, created_at, user_id, device_id, action, detail, kind(conn/file/alarm/console) |

密碼用 **bcrypt**（`argon2` crate 亦可）。JWT 用 `jsonwebtoken`。

## 4. 用戶端相容端點（權威規格，必須精確）

所有回應錯誤用頂層 `{"error": "<string>"}` 信封；`"Invalid token"` 用戶端會特殊處理（重置 token）。

| 方法 | 路徑 | 請求 | 回應 |
|---|---|---|---|
| POST | `/api/login` | `{username, password, id, uuid, type:"account", deviceInfo:{os,type,name}}` | `{access_token, type:"access_token", user:{name,display_name,avatar,status}}` |
| POST | `/api/logout` | `{id, uuid}` + Bearer | 成功 |
| POST | `/api/currentUser` | `{id, uuid}` + Bearer | `{user, verifier}`（verifier 為 token 簽章） |
| POST | `/api/ab/get` | `{}` + Bearer | `{data:"<JSON string>", updated_at:<number>}` |
| POST | `/api/ab` | `{data:"<JSON string>"}` + Bearer | 成功 |
| POST | `/api/heartbeat` | 設備心跳 | 成功 |
| POST | `/api/sysinfo` | 設備系統資訊 | 成功 |
| POST | `/api/audit/conn` | 連線審計 | 成功 |
| POST | `/api/audit/file` | 檔案傳輸審計 | 成功 |

**通訊錄 JSON 形狀**（`data` 欄位是**雙重編碼的字串**）：
```json
{ "peers": [{"id":"abcd","username":"","hostname":"","platform":"","alias":"","tags":[""]}], "tags": [] }
```

**登入流程**：驗證 username/password → 簽發 JWT（含 user id）→ 回 `access_token` + `user`。後續請求帶 `Authorization: Bearer <token>`。

## 5. 管理端點（給 Web 後台，自訂）

| 方法 | 路徑 | 功能 |
|---|---|---|
| POST | `/api/admin/login` | 管理員登入（回 JWT） |
| GET/POST | `/api/users` | 列表/新增使用者 |
| POST | `/api/users/{guid}/disable` `/enable` | 禁用/啟用 |
| DELETE | `/api/users/{guid}` | 刪除 |
| GET | `/api/devices` | 設備列表 |
| POST | `/api/devices/{guid}/disable` `/enable` | 禁用/啟用 |
| DELETE | `/api/devices/{guid}` | 刪除 |
| GET | `/api/audits/conn` `/file` `/alarm` `/console` | 審計日誌查詢 |
| GET | `/api/ab/personal` `/shared/profiles` `/peers` | 通訊錄查詢 |

管理端點與用戶端端點路徑不重疊，可共存於 `/api/*`。

## 6. 技術選型

- **Rust API**：`axum`（路由）+ `sqlx`（MySQL，含遷移）+ `jsonwebtoken`（JWT）+ `argon2`（密碼）+ `serde`/`serde_json` + `tower-http`（CORS）。
- **Web 後台**：Vite + React + TypeScript + `react-router` + 簡潔 CSS（無重型 UI 框架，個人用）。
- **hbbs/hbbr**：官方 `rustdesk/rustdesk-server` 鏡像。
- **MySQL**：官方 `mysql:8` 鏡像。

## 7. Docker 部署

`docker-compose.yml` 服務：
- `hbbs`：21115/21116(TCP+UDP)/21118
- `hbbr`：21117/21119
- `api`：21114（Rust 二進位）
- `web`：nginx 伺服靜態檔，反代 `/api` → api:21114
- `mysql`：資料庫，卷持久化

環境變數（`.env`）：`DATABASE_URL`、`JWT_SECRET`、`ADMIN_USER`/`ADMIN_PASS`（首次啟動建立管理員）、`RENDEZVOUS_SERVER`。

## 8. 自動化測試

- **Rust 單元測試**：`#[test]` — JWT 簽發/驗證、密碼 hash、通訊錄 JSON 序列化、錯誤信封。
- **Rust 整合測試**：`tests/` 用 `sqlx` 連測試 MySQL（或 `DATABASE_URL` 指向測試庫），起 axum app，用 `tower::ServiceExt` 打端點，驗證：
  - 登入成功/失敗/錯誤信封
  - 通訊錄 get/set 往返（雙重編碼）
  - 管理端點 CRUD
  - 未授權請求回 `{"error":"Invalid token"}`
- **CI**：GitHub Actions — `cargo test` + `cargo clippy` + `cargo fmt --check` + `npm run build` + `npm run lint`。

## 9. 里程碑

| 階段 | 內容 | 驗證 |
|---|---|---|
| M1 骨架 | Cargo 專案、config、db、JWT、登入端點、錯誤信封 | `cargo test` 登入測試通過 |
| M2 用戶端相容 | ab/get、ab、currentUser、logout、heartbeat、sysinfo、audit | 整合測試通過；**用真實 RustDesk 用戶端連上驗證** |
| M3 管理 API | users/devices/audits/ab 管理端點 | 整合測試通過 |
| M4 Web 後台 | 登入、使用者、設備、通訊錄、日誌頁面 | `npm run build` 通過；瀏覽器手測 |
| M5 Docker | compose 全服務、MySQL、持久化 | `docker compose up` 全跑通 |
| M6 收尾 | README、CI、端到端手測 | 用戶端登入+通訊錄同步成功 |

## 10. 風險

- **協定相容**：以用戶端原始碼為準，M2 用真實用戶端驗證（最大風險，已透過研究大幅降低）。
- **範圍**：個人用，不做 OIDC/LDAP/2FA/錄影上傳（`/api/record` 可留 stub 回成功）。
- **MySQL 依賴**：測試用獨立測試庫，避免污染。

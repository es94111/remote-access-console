# 補齊 RustDesk Server Pro 缺口 v0.9.0 — 實作計畫

> 歷史計畫，保留當時的假設；其中策略及連線限制的舊結論不適用於現行受管模式。現況請見[受管模式部署指南](docs/managed-deployment.md)。

比對官方 Pro 功能後，補齊 4 項可行且高價值的 Pro 功能。避開架構上不可能的（連線中斷、rendezvous 控制、策略執行需 Pro hbbs）與大工程（網頁用戶端）。

## 欲補齊功能

1. **SAML SSO** — 在既有 OIDC 旁加 SAML 2.0 登入分支（Azure AD / Okta / Keycloak 等）。
2. **自訂品牌（白標）** — 後台設定 logo / 品牌名 / 主題色，套用到登入頁、管理後台、config.json。
3. **告警通知（Webhook + Email）** — alarm 審計事件觸發時，依設定寄 Email 或 POST webhook。
4. **設備連線歷史 + 設定備份/還原 + Health check** — 三個中小項。

## 設計原則（沿用既有模式）

- 設定存 `settings` k/v 表（`admin_settings::get_setting`/`set_setting`）；機密不回傳明文（沿用 OIDC 的 `has_secret` 模式）。
- 管理端點用 `ConsoleUser` + `require_perm`；新權限鍵加入 `admin_roles::permissions_catalog`。
- 前端：`api.ts` 加 typed interface + method；`Settings.tsx` 加 Card 區塊；`App.tsx` 視需要加路由。
- 遷移冪等（`ensure_column` / `CREATE TABLE IF NOT EXISTS`），舊 DB 自動升級。
- 不破壞既有相容端點與測試。

---

## 第 1 部分：SAML SSO

### 相依
`Cargo.toml` 加 `saml2`（純 Rust SAML 解析；或評估 `openssl` + 手寫 XML 解析）。採用較輕量方案：用 `reqwest`（已有）抓 IdP metadata，用 `quick-xml` 解析 Assertion（加 `quick-xml` 到 Cargo.toml），不引重型 SAML crate。SAML Response 簽章驗證用 `openssl`（或沿用既有 TLS 栈）。**先做 SP-initiated（Redirect 到 IdP → ACS 回呼）**，IdP-initiated 次要。

### 新檔 `api/src/routes/admin_saml.rs`
設定端點（`ConsoleUser` + `require_perm("saml:*")`，存 settings k/v：`saml_enabled`、`saml_entity_id`、`saml_idp_metadata_url`、`saml_idp_sso_url`、`saml_acs_url`、`saml_cert`（IdP 公鑰 PEM，用於驗簽）、`saml_display_name`）：
- `GET/POST /api/admin/settings/saml`（讀不回 cert 明文 → `has_cert`；寫 cert 留空保留原值）
- `POST /api/admin/settings/saml/test`（抓 IdP metadata URL，回 entityID / SSO URL / 簽章憑證是否存在）

`SamlFull::load(pool)` 供登入流程用（含 cert）。

### 登入流程（`client.rs`）
- `login_options`：加 `saml` 到 `login` 陣列（依 `saml_enabled`），回傳 `saml: bool`。
- 新端點 `GET /api/saml/redirect` → 產生 SAML AuthnRequest（base64 編碼），302 到 IdP SSO URL（帶 `SAMLRequest` + `RelayState`=隨機 state，存進 `saml_states()` 記憶體 map，沿用 `oauth_states()` 模式）。
- 新端點 `POST /api/saml/acs`（Assertion Consumer Service）→ 收 `SAMLResponse` + `RelayState`，base64 解碼、`quick-xml` 解析 Assertion、用 IdP cert 驗簽（openssl）、取 `NameID`（或 `email` attribute）找/建使用者（沿用 OIDC callback 的找/建使用者邏輯）、簽 JWT、回 `Html` + `sessionStorage.setItem('rustdesk_sso_result', ...)` 302 回 `/login?sso=1`（與 OIDC callback 完全一致的收尾）。
- `SAML_REDIRECT_URI` 環境變數 fallback（對應 `OIDC_REDIRECT_URI`）。

### `mod.rs` 路由
```
.route("/api/saml/redirect", get(client::saml_redirect))
.route("/api/saml/acs", post(client::saml_acs))
.route("/api/admin/settings/saml", get(admin_saml::get_saml_config).post(admin_saml::set_saml_config))
.route("/api/admin/settings/saml/test", post(admin_saml::test_saml))
```

### 前端
- `api.ts`：`SamlConfig` / `SamlConfigSet` interface + `api.getSamlConfig` / `api.setSamlConfig` / `api.testSaml`。
- `Settings.tsx`：OIDC 卡片下方加「SAML（SSO）」Card（entity_id / metadata URL / SSO URL / ACS URL / cert / display_name + 測試按鈕 + 狀態 badge）。
- `Login.tsx`：若 `login_options` 含 `saml`，加「SAML 登入」按鈕 → 跳 `/api/saml/redirect`。

### 權限鍵
`permissions_catalog` 增補 `saml:view`、`saml:update`。

---

## 第 2 部分：自訂品牌（白標）

### 新檔 `api/src/routes/admin_branding.rs`
設定端點（存 settings k/v：`branding_app_name`、`branding_logo_data`（base64 data URI，避免新表；限制 ≤ 100KB）、`branding_primary_color`、`branding_login_subtitle`）：
- `GET /api/branding` — **公開端點**（無需登入，登入頁未登入時要讀），回 `{ app_name, logo_url, primary_color, login_subtitle }`。logo 回 data URI。
- `GET/POST /api/admin/settings/branding`（需 `settings:view`/`settings:update`，讀寫同 settings）。
- logo 上傳：前端轉 base64 data URI POST，後端存 settings（value 可能大，TEXT 欄位足夠）。

### 套用
- **登入頁 / 後台**：前端啟動時 `GET /api/branding`，存 React context / localStorage；`App.tsx` 用 `app_name` 替換硬編碼「RustDesk」標題、`logo_url` 替換 icon、`primary_color` 注入 CSS 變數 `--brand-primary`（影響按鈕/連結/accent）。
- **config.json**：`client.rs::client_config` 輸出加 `custom-app-name`（若 `branding_app_name` 非空），讓用戶端顯示自訂名稱。
- **寄信**：`smtp.rs::send_email` 標題前綴用 `branding_app_name`（取代硬編碼「RustDesk 寄信測試」），讓通知信件帶品牌名。

### `mod.rs` 路由
```
.route("/api/branding", get(admin_branding::public_branding))
.route("/api/admin/settings/branding", get(admin_branding::get_branding).post(admin_branding::set_branding))
```

### 前端
- `api.ts`：`Branding` interface + `api.getBranding`（公開）/ `api.getBrandingAdmin` / `api.setBranding`。
- 新 `web/src/context/BrandingContext.tsx`：啟動載入，提供 `useBranding()`。
- `App.tsx`：包 `BrandingProvider`，document.title 動態設、主題色 CSS 變數、logo。
- `Login.tsx`：顯示 logo + app_name + subtitle。
- `Settings.tsx`：加「自訂品牌」Card（app_name / logo 上傳預覽 / primary_color color picker / login_subtitle + 即時預覽）。

---

## 第 3 部分：告警通知（Webhook + Email）

### 新表（`db.rs` 遷移）
- `alarm_rules(id, guid, enabled BOOL, name VARCHAR, kinds VARCHAR, min_severity INT, webhook_url TEXT, email_to VARCHAR, created_at)` — kinds 為逗號分隔（如 `alarm_0,alarm_1` 或 `*` 全部）；min_severity 為 alarm `typ` 數字下限。

### 新檔 `api/src/routes/admin_alarm_rules.rs`
`require_perm("alerts:manage")`：
- `GET/POST /api/admin/alarm-rules`（列表 / 建立）
- `PUT/DELETE /api/admin/alarm-rules/:guid`（改 / 刪）
- `POST /api/admin/alarm-rules/:guid/test`（依規則寄一封測試通知 / POST webhook）

### 觸發點（`client.rs::insert_audit`）
在 `insert_audit` 寫入 `kind="alarm"` 成功後，**非同步 fire-and-forget**（`tokio::spawn`，不阻擋審計上傳回應）查 `alarm_rules`，命中則：
- **Email**：用 `crate::smtp::send_email`（已存在）寄到 `email_to`，主題含設備 ID + alarm 類型。
- **Webhook**：用 `reqwest::Client` POST JSON `{alarm_type, device_id, detail, created_at}` 到 `webhook_url`，失敗只記 log 不影響審計。
- 去重/限流：同一設備同一 alarm 類型 5 分鐘內只通知一次（記憶體 `DashMap` 或 settings 計數；先用簡單記憶體 map，重啟歸零，個人用可接受）。

### `mod.rs` 路由
```
.route("/api/admin/alarm-rules", get(admin_alarm_rules::list).post(admin_alarm_rules::create))
.route("/api/admin/alarm-rules/:guid", put(admin_alarm_rules::update).delete(admin_alarm_rules::delete))
.route("/api/admin/alarm-rules/:guid/test", post(admin_alarm_rules::test_rule))
```

### 前端
- `api.ts`：`AlarmRule` interface + CRUD methods + testRule。
- 新頁 `web/src/pages/AlarmRules.tsx`：列表 + 新增/編輯對話框（名稱 / 啟用 / alarm 類型多選 / webhook URL / email 收件 / 測試按鈕）。
- `App.tsx`：加路由 `/alarm-rules` + NAV 項（perm `alerts:manage`）。

### 權限鍵
`permissions_catalog` 增補 `alerts:manage`。

---

## 第 4 部分：設備連線歷史 + 設定備份/還原 + Health check

### 4a 設備連線歷史頁
- `GET /api/admin/devices/:guid/history?limit=&offset=`（需 `devices:list`）— 從 `audit_logs` 撈該設備的 conn/file/alarm 紀錄（`device_id` 對應），回時間軸。
- 前端：`Devices.tsx` 設備列加「歷史」按鈕 → Modal 或新頁 `DeviceHistory.tsx` 顯示時間軸（時間 / 類型 / 動作 / 詳情 / 備註）。

### 4b 設定備份/還原
- `GET /api/admin/settings/export`（需 `settings:view`）— 匯出 JSON：所有 `settings` k/v + 所有 `admin_roles` + `strategies` + `control_roles` + `alarm_rules`（不含使用者/設備/通訊錄等業務資料，純「設定」層）。回 `application/json` + `Content-Disposition: attachment; filename=rustdesk-settings-backup.json`。
- `POST /api/admin/settings/import`（需 `settings:update`）— body 為匯出的 JSON，冪等 upsert（settings 用 `set_setting`，roles/strategies 用 INSERT...ON DUPLICATE 或先刪後插）。回 `{ imported: { settings, roles, strategies, ... } }` 計數。
- 前端：`Settings.tsx` 加「設定備份」Card：下載備份按鈕 + 上傳還原（檔案選擇 → POST）+ 確認對話框。

### 4c Health check
- `GET /api/health` — **公開端點**，無需登入，回 `{ status: "ok", db: true/false, version: "0.9.0" }`。檢查 DB 連線（`SELECT 1`）。
- 給 Docker `HEALTHCHECK` / LB 探活用。`docker-compose.yml` api 服務加 `healthcheck` 區塊。
- 前端不需要 UI（純探活）。

### `mod.rs` 路由
```
.route("/api/admin/devices/:guid/history", get(admin_devices::device_history))
.route("/api/admin/settings/export", get(admin_settings::export_settings))
.route("/api/admin/settings/import", post(admin_settings::import_settings))
.route("/api/health", get(admin_settings::health_check))
```

### 權限鍵
`4a` 用既有 `devices:list`；`4b` 用既有 `settings:view`/`settings:update`；`4c` 公開。

---

## 第 5 部分：收尾

- `README.md`：更新功能清單（加 SAML SSO / 自訂品牌 / 告警通知 / 設備歷史 / 設定備份 / Health check），架構限制段落不變。
- `SRS.md`：加 0.9.0 版本歷程行。
- `changelog.json`：加 0.9.0 release 條目，版號升 0.9.0。
- `.env.example`：加 `SAML_REDIRECT_URI`。
- `Cargo.toml`：加 `quick-xml`、`openssl`（若 saml2 crate 更省事則改用 `saml2`；實作時評估）。
- `config.rs`：加 `SAML_REDIRECT_URI` env fallback。
- 測試（`api_test.rs`）：
  - SAML 設定往返 + test 端點（無真實 IdP，只測設定存取與錯誤路徑）。
  - 品牌 GET 公開端點 + admin 設定往返 + config.json 帶 `custom-app-name`。
  - 告警規則 CRUD + test_rule。
  - 設備歷史查詢。
  - 設定匯出 → 還原往返（export 後 import，驗證 settings 還原）。
  - health check 回 200 + db 狀態。
  - CI 既有流程跑 `cargo test` + `clippy` + `fmt` + `npm build`。
- 遷移：`alarm_rules` 表冪等，舊 DB 自動升級。

## 檔案變更總覽

**新增（api）：** `routes/admin_saml.rs`、`routes/admin_branding.rs`、`routes/admin_alarm_rules.rs`
**新增（web）：** `pages/AlarmRules.tsx`、`pages/DeviceHistory.tsx`（或併入 Devices Modal）、`context/BrandingContext.tsx`
**修改（api）：** `db.rs`（alarm_rules 遷移）、`routes/mod.rs`（路由）、`routes/client.rs`（SAML redirect/acs、login_options、insert_audit 觸發告警、client_config 帶品牌名）、`routes/admin_roles.rs`（perm_catalog 增補）、`routes/admin_settings.rs`（export/import/health）、`routes/admin_devices.rs`（device_history）、`smtp.rs`（標題用品牌名）、`config.rs`（SAML_REDIRECT_URI）、`Cargo.toml`、`lib.rs`（version 常數）
**修改（web）：** `api.ts`、`App.tsx`（BrandingProvider + 路由 + NAV + 主題色）、`Login.tsx`（SAML 按鈕 + 品牌顯示）、`Settings.tsx`（SAML / 品牌 / 告警規則入口 / 設定備份 Card）、`Devices.tsx`（歷史按鈕）
**修改：** `README.md`、`SRS.md`、`changelog.json`、`.env.example`、`docker-compose.yml`（healthcheck）

## 風險與取捨

- **SAML 簽章驗證**是安全關鍵；若不驗簽或驗簽錯誤，偽造 SAML Response 即可登入任一帳號。實作時必須用 IdP 公鑰驗簽；測試只能覆蓋設定往返與錯誤路徑，文件註明需自備 IdP 實測。若 `quick-xml` + `openssl` 手寫驗簽風險過高，改用 `saml2` crate（較重但驗簽成熟）。
- **品牌 logo** 以 base64 data URI 存 settings（≤100KB），避免新表與檔案系統；極大 logo 會撐大 DB row，限制大小 + 前端壓縮預覽。
- **告警觸發**用 `tokio::spawn` fire-and-forget，審計上傳不會因通知失敗而失敗；但 spawn 失敗（極罕見）會漏通知。去重用記憶體 map，重啟歸零（個人用可接受；文件註明）。
- **設定還原**採 upsert 不刪既有資料（避免誤刪）；使用者/設備等業務資料不納入備份（純設定層）。
- SAML ACS 用 POST 接收 IdP 回呼，需確認反向代理/nginx 不擋 POST body 大小。

## 實作順序

1. **品牌**（單純、立即有視覺回饋，且 SAML/告警通知信件會用到品牌名）→
2. **Health check**（最小，快速完成）→
3. **設定備份/還原**（獨立，為後續設定累積保險）→
4. **設備連線歷史**（獨立小項）→
5. **告警通知**（中等工作量）→
6. **SAML SSO**（最複雜，最後做，可獨立驗證）→
7. 收尾（README/SRS/changelog/env/test/CI）。
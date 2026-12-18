# 補齊 RustDesk Server Pro 缺口 — 實作計畫

> 歷史計畫，保留當時的假設；其中策略、控制角色及連線限制的舊結論不適用於現行受管模式。現況請見[受管模式部署指南](docs/managed-deployment.md)。

比對官方 https://rustdesk.com/docs/zh-tw/self-host/rustdesk-server-pro/ 後，使用者選定補齊四大類：身分整合（OIDC+LDAP）、策略+控制角色、稽核增強、通訊錄回收站+audit/console；管理角色權限改勾選 UI。架構限制功能（中斷連線、rendezvous 存取控制）略過；**多中繼地理位置自動選擇**改以「API 層在 config.json 下載時依設備群組/GeoIP 選擇」實作，相容 OSS hbbs（不需 Pro 版）。

## 設計原則

- 沿用現有模式：遷移用冪等 `CREATE TABLE IF NOT EXISTS` + `ensure_column`；設定存 `settings` k/v 表（`admin_settings::get/set_setting`）；管理端點用 `ConsoleUser` + `require_perm`；前端 `api.ts` 加 typed method + 對應 page/component。
- 不破壞既有協定相容端點與測試。新遷移冪等，舊 DB 升級自動補欄位/表。
- 受 Pro hbbs 限制的策略/控制角色：實作完整 API+UI 管理介面與中繼資料儲存，README 註明「同步/執行需 Pro 版 hbbs 才會真正生效」。
- 權限模型維持現有逗號分隔權限鍵（`require_perm` 全呼叫點不動），只把前端輸入從「手打字串」改成「勾選清單」+ 後端提供可用權限鍵清單 API。先不升級三範圍，避免大重構（後段留擴充空間）。

---

## 第 1 部分：管理角色權限勾選 UI

後端補一個可用權限鍵的中繼資料端點，前端 Roles 頁改成勾選。

### API
- `GET /api/admin/permissions/catalog` → 回 `{ groups: [{ key, label, perms: [{key,label}] }] }`。集中定義在 `api/src/routes/admin_roles.rs` 一個 `fn perm_catalog()`，常數列表。讀取需 `roles:list` 權限。

### 前端
- `Roles.tsx`：新增/編輯對話框改用按群組分組的 checkbox 網格（沿用 `CheckField` 風格自繪，因要橫向多欄），勾選 → 組逗號字串送後端。顯示列用既有 tag-list。補「編輯」按鈕（現有只有刪除）→ `PUT /api/admin/roles/:guid`（後端已有 `update_role`，前端 `api.ts` 缺 method，補上）。

### 權限鍵擴充
為配合新增的策略/控制角色頁面，`perm_catalog()` 增補：`strategies:list`、`strategies:create`、`strategies:update`、`strategies:delete`、`control-roles:list`、`control-roles:edit`、`oidc:view`、`oidc:update`、`ldap:view`、`ldap:update`、`audits:export`、`api-tokens:manage`。

---

## 第 2 部分：身分整合（OIDC + LDAP）

純 API 登入流程，可完整生效。

### 新檔 `api/src/routes/admin_oidc.rs`
設定端點（`ConsoleUser` + `require_perm("oidc:*")`，存 settings k/v：`oidc_enabled`、`oidc_issuer`、`oidc_client_id`、`oidc_client_secret`、`oidc_scopes`、`oidc_display_name`）：
- `GET/POST /api/admin/settings/oidc`
- `POST /api/admin/settings/oidc/test`（向 issuer 的 `.well-known/openid-configuration` 探測）

用戶端登入流程（`client.rs`）擴充 `type:"oauth"` 分支（目前直接回未支援）：
- 新端點 `GET /api/oauth/redirect?state=` → 302 到 IdP authorize URL（state=隨機 nonce 存 settings/記憶體表）
- 新端點 `GET /api/oauth/callback?code=&state=` → 用 code 換 token、取 userinfo、依 email 找/建使用者、簽 JWT、302 回帶 token 的前端 URL。
- `login_options` 的 `oauth` 改依 `oidc_enabled` 動態回傳。

相依：`reqwest`（加到 Cargo.toml，features `json`,`rustls-tls`）做 OIDC HTTP。純 std/reqwest，不引重型 OIDC crate。

### 新檔 `api/src/routes/admin_ldap.rs`
設定端點（存 settings：`ldap_enabled`、`ldap_url`、`ldap_bind_dn`、`ldap_bind_password`、`ldap_user_base`、`ldap_user_filter`、`ldap_display_name_attr`）：
- `GET/POST /api/admin/settings/ldap`
- `POST /api/admin/settings/ldap/test`（bind + 搜一個測試帳號）

登入整合：`client.rs::login` 的 `type:"account"` 分支，若密碼驗證失敗且 `ldap_enabled`，嘗試 LDAP bind：成功則（首次）自動建使用者（email/顯示名取自 LDAP 屬性）、（之後）直接簽 token。用 `ldap3` crate（加到 Cargo.toml）。

---

## 第 3 部分：策略（Strategy）+ 控制角色（Control Role）

API+UI 完整管理介面；同步/執行需 Pro hbbs，README 註明。

### 新表（db.rs 遷移）
- `strategies(id, guid, name, enabled BOOL, settings JSON TEXT, created_at)` — settings 存用戶端設定鍵值（如 `allow-clipboard`、`enable-audio`… 的開關），JSON 字串。
- `user_strategies(user_id UNIQUE FK, strategy_id FK)`、`device_strategies(device_guid, strategy_id)`、`device_group_strategies(device_group_id UNIQUE FK, strategy_id FK)` — 指派關係（官方優先級：設備>使用者>群組，僅一個策略/設備，靠 UNIQUE 約束）。
- `control_roles(id, guid, name, perms JSON TEXT, created_at)` — perms 存 12 權限 × 3 態的 JSON。內建「Default」種子。
- `user_control_roles(user_id UNIQUE FK, control_role_id FK)` — 每人一個控制角色。

### 新檔 `api/src/routes/admin_strategies.rs`
`ConsoleUser`+`require_perm("strategies:*")`：
- `GET /api/admin/strategies`（列表）、`POST`（建）、`PUT /api/admin/strategies/:guid`（改含 enabled）、`DELETE`、`POST /api/admin/strategies/:guid/assign`（body: `{target_type:"user"|"device"|"device_group", target_guid}`）、`DELETE` 同路徑移除。
- `GET /api/admin/strategies/catalog` → 可用的用戶端設定鍵清單（供前端勾選）。

### 新檔 `api/src/routes/admin_control_roles.rs`
`require_perm("control-roles:*")`：
- `GET/POST /api/admin/control-roles`、`PUT/DELETE /api/admin/control-roles/:guid`。
- `POST /api/admin/users/:guid/control-role`（指派）、`api.ts` 補 method。
- `GET /api/admin/control-roles/catalog` → 12 權限 × 3 態的中繼資料（供前端勾選 UI）。

### 前端
- 新頁 `web/src/pages/Strategies.tsx`、`web/src/pages/ControlRoles.tsx`，掛進 `App.tsx` 路由與 NAV（perm 鍵 `strategies:list`/`control-roles:list`）。
- Strategy 編輯器：名稱 + enabled + 設定勾選網格 + 指派對話框（選 user/device/device_group）。
- ControlRole 編輯器：12 權限列 × 3 態 radio（用戶端設定/啟用/停用）。

---

## 第 4 部分：稽核增強

### 4a CSV 匯出
- `GET /api/audits/:kind/export?limit=&offset=&...` → `text/csv` 串流。沿用 `admin_audits` 的篩選，補 `Content-Disposition: attachment`。需 `logs:view`。每批 ≤1000。前端 Audits 頁工具列加「匯出 CSV」按鈕（`api.ts` 加 `exportAudits` 走 blob 下載）。

### 4b 連線備註
- `audit_logs` 補欄 `note TEXT`（ensure_column）。
- `client.rs::insert_audit`：conn 類若 body 含 `note` 寫入。
- `POST /api/audits/:id/note`（需 `logs:view`，官方「有檢視權限可編輯」）；`admin_audits` 輸出含 `note`。前端 Audits conn tab 加可編輯備註欄。

### 4c API token
- 新表 `api_tokens(id, guid, name, token_hash, created_at, last_used_at)`。
- `GET/POST/DELETE /api/admin/api-tokens`（需新權限 `api-tokens:manage`）；建立回明文 token 一次。token 用於 `GET /api/audits/:kind?api_token=`（查詢用，不需 Bearer）。`AuthUser`/extractor 補 api_token 旁路驗證。

### 4d 三個設定開關
存 settings k/v，在 Settings.tsx「其他」區加勾選：
- `only_admin_can_view_logs`（預設 false）→ `admin_audits::list_audits` 非管理員且此開關 on → 403。
- `disable_accessible_devices`（預設 false）→ `client.rs::accessible_peers`/`accessible_device_groups` 此開關 on → 回空。
- `allow_share_ab_cross_group`（預設 true）→ `admin_ab::share` 非管理員分享到「其他群組」時檢查。

---

## 第 5 部分：通訊錄回收站 + audit/console 端點

### 5a 回收站
- `address_books` 既有 `peers` 表是「整個通訊錄一列」結構；回收站對應「通訊錄內的單一 peer 條目」。但本專案 peer 存在 ab JSON blob 內，無獨立列可軟刪。
- 採最小侵入方案：`admin_ab` 的 `delete_peer`（`/api/ab/peer/:guid` DELETE）改為軟刪——把被刪 peer 移到通訊錄 JSON 的 `trash: []` 陣列而非真刪；新端點 `GET /api/ab/:guid/trash` 列回收站、`POST /api/ab/:guid/restore`（body peer_id）還原、`DELETE /api/ab/:guid/trash/:peer_id` 永久刪。client `ab_get` 仍只回 `peers`/`tags`（不回 trash，保持用戶端相容）。
- 前端 AddressBooks 頁補「回收站」對話框。

### 5b audit/console 用戶端端點
- `client.rs` 補 `audit_console` handler + `build_router` 註冊 `POST /api/audit/console`（複用 `insert_audit` kind="console"）。被控端上傳主控台操作事件。

### 5c 部署預設
存 settings k/v：`preset_address_book_name`/`-tag`/`-alias`/`-password`/`-note`，Settings.tsx 加區。`client.rs::devices_deploy`/邀請註冊時套用（輕量）。

---

## 第 6 部分：收尾

- `README.md` 更新功能清單與架構限制說明（策略/控制角色需 Pro hbbs 才生效；OIDC/LDAP/CSV/token/回收站可完整生效）。
- `.env.example` 補 OIDC/LDAP 環境變數 fallback 區塊。
- `Cargo.toml` 加 `reqwest`、`ldap3`。
- 測試：`api_test.rs` 補 OIDC 設定往返、LDAP 設定往返、策略 CRUD+指派、控制角色 CRUD、CSV 匯出、api token 查詢、回收站軟刪還原、audit/console 端點、三設定開關。CI 既有流程跑 `cargo test`+`clippy`+`fmt`+`npm build`。
- 遷移：所有新表/欄位冪等，舊 DB `docker compose up` 自動升級。

## 檔案變更總覽

**新增（api）：** `routes/admin_oidc.rs`、`routes/admin_ldap.rs`、`routes/admin_strategies.rs`、`routes/admin_control_roles.rs`、`routes/admin_apitokens.rs`
**新增（web）：** `pages/Strategies.tsx`、`pages/ControlRoles.tsx`、`components/PermissionGrid.tsx`（共用勾選網格）
**修改（api）：** `db.rs`（遷移+種子）、`routes/mod.rs`（路由+extractor api_token 旁路）、`routes/client.rs`（oauth/ldap/audit_console/preset/軟刪）、`routes/admin_roles.rs`（perm_catalog）、`routes/admin_audits.rs`（note+csv+開關）、`routes/admin_ab.rs`（回收站+share開關）、`routes/admin_settings.rs`（oidc/ldap/開關/preset 端點）、`models.rs`（新結構）、`Cargo.toml`、`config.rs`（env fallback）
**修改（web）：** `api.ts`、`App.tsx`（路由+NAV）、`pages/Roles.tsx`、`pages/Audits.tsx`、`pages/Settings.tsx`、`pages/AddressBooks.tsx`、`pages/Users.tsx`（控制角色指派）
**修改：** `README.md`、`.env.example`

## 風險與取捨

- OIDC/LDAP 完整可用但需真實 IdP/LDAP 伺服器才能端到端驗證；測試只覆蓋設定往返與錯誤路徑，文件註明需自備 IdP 實測。
- 策略/控制角色管理介面完整，但「同步到用戶端」需 Pro hbbs；README 明確標示以免誤解為完整生效。
- 回收站採 JSON `trash` 陣列方案（因 peer 無獨立列），多用戶端同時編輯有競態風險——與既有 ab blob 寫入一致，不額外加鎖（個人用規模可接受）。
- 權限鍵維持逗號字串模型不升級三範圍，避免動 `require_perm` 全呼叫點的大重構；catalog 端點讓前端勾選，後續若要三範圍可在 catalog 加 scope 欄位擴充。
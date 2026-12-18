# API 相容性矩陣與升級防護

本專案的用戶端相容 API 是依官方 RustDesk 用戶端原始碼逆向實作的協定
（官方 Server Pro 的管理 API 與相容保證不適用於本專案）。上游用戶端升級時，
端點或欄位變化可能靜默弄壞登入、通訊錄、心跳或審計。本文件與下列機制
共同防護：

| 機制 | 位置 | 作用 |
|---|---|---|
| 契約清單（manifest） | `upstream/api-contract.json` | 每個相容端點的方法、路徑、認證、上游呼叫點、狀態（verified／partial／deviation／extension） |
| 契約測試 | `api/src/routes/contract_tests.rs`（lib，CI 執行） | manifest 與 `upstream/sources.json` 版本一致；每端點路由存在、未登入授權邊界、錯誤信封、畸形輸入不洩漏 |
| 成功路徑契約測試 | `api/tests/api_test.rs` `client_api_contract_endpoints` 等（CI MySQL） | 回應形狀、雙重編碼、空 body、跨使用者／API token scope 邊界 |
| 上游變化偵測 | `scripts/check-upstream-api.py` | 掃描新上游原始碼的 `/api/...` 呼叫點，與 manifest 比對，差異 exit 1 |
| 錯誤信封 | `api/src/error.rs` | 所有 `/api/` 錯誤回 `{"error": "..."}`；內部錯誤只回通用訊息 |

## 相容矩陣

| 本專案版本 | 上游 client | 上游 server（hbbs/hbbr） | 已驗證端點 | 驗證方式 |
|---|---|---|---|---|
| v0.20.0 | 1.5.5（`c8fcee54`） | 1.1.16（`73523b31`） | manifest 47 條：verified 31、partial 3、deviation 1、extension 12（見下） | 契約測試＋整合測試（CI）、偵測腳本對鎖定版實跑一致 |
| v0.19.0 以前 | 1.5.5 | 1.1.16 | 無系統化契約測試；已知缺 `GET /api/ab`、`GET /api/audit/conn/active`、`PUT /api/audit`，`currentUser` 回應形狀與 OIDC `user.info` 不符 | — |

鎖定版本權威來源為 `upstream/sources.json`；manifest 的 `pinned` 必須與其
一致，契約測試會擋下不一致的提交。

### BE-API-20 上游協定查證（2026-12-18）

查證只讀取公開的 `rustdesk/rustdesk` client 原始碼。`upstream/` 沒有既有
source checkout；鎖定版依 `upstream/sources.json` 取 1.5.5
（`c8fcee54fa301850cbe22190e0c2dc38ba4f67bf`）。查證時公開 `master` HEAD 是
`e52d5a3c74c51fd0bd2862835576f529fb366940`
（commit 時間 2026-12-18 19:21:16 +08:00；上游 `Cargo.toml` 仍標示 1.5.5），而可取得的
最高數字版 tag 也是 1.5.5。兩份都是暫存目錄的 depth-1 sparse checkout，
僅含掃描所需 `src/` 與 `flutter/lib/`，沒有加入本 repo。

掃描結果：

| 查證對象 | 命令結果 |
|---|---|
| scanner self-test | `python3 scripts/check-upstream-api.py --self-test` → `self-test OK` |
| 鎖定版 1.5.5 | 掃描 35 條 API 路徑；manifest 35 條；`OK`，無新增／消失 |
| 公開 master `e52d5a3…` | 掃描 35 條 API 路徑；manifest 35 條；`OK`，無新增／消失 |

初次 GitHub REST `releases/latest` 查詢回 403；後續重查成功，tag 為 1.5.5，
與可讀取的最高數字版 Git tag refs 一致。scanner 只比較 API 路徑集合，所以另逐項比對以下請求、
回應與呼叫點。最新 master `e52d5a3…` 的 `src/hbbs_http/sync.rs` 與前次查證的
master `4bc7c921…` 相同；因此以下行號仍適用。鎖定版與目前 master 除了
switch-grant 的 API base URL 取得方式外，這四項的路徑和協定形狀未變。

#### 查證項目與狀態結論

- **`POST /api/plugin-sign` — 維持 `extension`。** 鎖定版與目前 master 的
  `src/`、`flutter/lib/` 掃描和字面搜尋都沒有呼叫點，故上游沒有可列的
  檔案／行號，也沒有上游 request/response shape。這是不存在的證據，不是
  漏列呼叫點。本 repo 的 bearer-auth JSON stub 收 JSON、回 `{}`，見
  `api/src/routes/client.rs:1061-1068`；不要將本端 stub 當成 upstream 契約。
- **`POST /api/sysinfo` 與 `preset-*` — 維持 `partial`。** 鎖定版與 master
  的請求組成及回應判斷都在 `src/hbbs_http/sync.rs:141-191,204-240`：
  JSON body 是 `get_sysinfo()` 加上 `version`、`id`、`uuid` 與選填
  `preset-*` 欄位；回應讀純文字 `SYSINFO_UPDATED`，並特別處理
  `ID_NOT_FOUND`。本端只使用 `id`／`uuid`、`os`、`platform`、`name`，其他
  preset 欄位不會套用，見 `api/src/routes/client.rs:840-890`；設備指派仍走
  `--assign`／部署預設。
- **`POST /api/heartbeat` 與 `strategy.config_options` — 維持 `partial`。**
  鎖定版與 master 的 `StrategyOptions` 型別在
  `src/hbbs_http/sync.rs:60-66`；請求、回應解析在 `:247-294`。請求為
  `{id,uuid,ver,conns?,modified_at}`；回應可帶 `sysinfo`、`disconnect:[i32]`、
  `strategy:{config_options:{String:String},extra:{String:String}}`、
  `modified_at:i64`。client 會套用允許的 `config_options`，但在
  `:312-357` 過濾伺服器／信任、認證及部分 preset 設定。本端一般 heartbeat
  只回 `{}`，不下發 `strategy`／`disconnect`，見
  `api/src/routes/client.rs:785-835`；受管模式另走 extension
  `/api/managed/heartbeat`。
- 本端未認證 heartbeat/sysinfo 僅接受 ≤64 字且符合 `[A-Za-z0-9_.-]` 的設備 ID；未知 ID 依 `(guid, reporter_ip)` 聚合至 `device_sightings`，管理員可由 `/api/admin/device-sightings` 檢視並核准。UUID 已綁定的設備預設只接受相符 UUID 更新 metadata；舊版空 UUID 用戶端只更新 last_online/IP。`uuid_binding_enforce=false` 是 metadata 的 log-only 相容模式，會在 mismatch 告警後按舊行為更新 metadata，但不重綁 UUID；登入 owner 防搶占始終啟用。
- **`POST /api/switch-grant` — 維持 `partial`，不需改協定。** 鎖定版呼叫、
  請求、回應及簽章組裝分別見
  `src/hbbs_http/sync.rs:417,431-445,452-477,483-504`；master 對應為
  `:417-420,434-448,455-481,486-507`。請求 JSON 為
  `{id,switch_code_verifier,timestamp,signature}`；Ed25519 簽章涵蓋
  `switch-grant\0{id}\0{verifier}\0{timestamp}`。回應 JSON 至少讀取
  `accepted:boolean`；拒絕時另需 `server_time:i64`，client 會以該時間重簽
  重試一次。master 將 API base URL 來源由
  `ui_interface::get_api_server()` 改為 `common::get_api_server(...)`，
  endpoint／payload／reply 不變。本端僅接受有登記公鑰的受管設備；其他設備
  fail-closed 回 `accepted:false`，見 `api/src/routes/client.rs:1070-1137`。

### 狀態定義

- **verified**：上游呼叫點已對照，請求／回應形狀與授權邊界有測試鎖住。
- **partial**：已實作但有已知差異，差異寫在 manifest `notes`：
  - `POST /api/heartbeat`：一般模式不下發 strategy／disconnect
    （受管模式走 `/api/managed/heartbeat`）。
  - `POST /api/sysinfo`：`preset-*` 欄位忽略（指派用 `--assign`／部署預設）。
  - `POST /api/switch-grant`：Ed25519 簽章驗證僅受管設備可通過；
    一般模式設備無登記公鑰，回 `accepted: false`。
- **deviation**：刻意偏離上游協定：
  - `POST /api/record`：上游為無認證 chunk 上傳，且原廠 build 的
    ENABLE 旗標無 setter、疑似不可達；本專案要求使用者 JWT 與標頭契約，
    避免未認證大檔寫入（見 [RECORDINGS.md](RECORDINGS.md)）。
- **extension**：上游用戶端不呼叫的本專案延伸（Web 主控台、SAML、
  受管模式自訂協定等），仍納入路由存在與授權邊界測試。

### 協定怪癖（改版時勿「修正」）

- 通訊錄寫入端點成功必須回 **200 空 body**，回 `{}` 會被用戶端判定失敗。
- legacy `GET/POST /api/ab` 的 `data` 是雙重編碼字串，內層
  `tag_colors` 再字串化一層；新版 `/api/ab/peers` 無雙重編碼，
  `/api/ab/tags/{guid}` 回裸陣列。
- 讀取類通訊錄端點是 POST 空 body；群組端點是 GET 分頁 `{total, data}`。
- `POST /api/login` 的 `type` 只有 `access_token`／`email_check`；
  `tfa_check` 只出現在 `tfa_type`。`user.info` 為上游 Rust 解析必填。
- `POST /api/currentUser` 頂層即 user 物件（非包裝）。
- sysinfo 成功回純文字 `SYSINFO_UPDATED`；sysinfo_ver 回純文字版本。
- 審計上傳成功為 200 空 body，靠 `nonce` 去重；`info` 為字串化 JSON。
- `GET /api/audit/conn/active` 回 JSON 字串字面值 guid；
  `PUT /api/audit` 成功判斷只看 200。
- 多數上游 Rust POST 不看 HTTP 狀態碼，錯誤必須以 body 表達
  （`{"error": ...}`、純文字哨兵、`result` 欄位）。
- 未登入錯誤必須是 `{"error":"Invalid token"}`，用戶端據此清 token。

## 上游升級檢查清單

升級 `upstream/sources.json` 鎖定的 client／server 版本前，依序執行：

1. 取得新版上游原始碼（唯讀），跑偵測腳本：
   `python3 scripts/check-upstream-api.py <upstream-client-checkout>`
   - 有新增路徑：評估實作，更新 manifest（呼叫點、狀態、notes）、
     契約測試與本文件後才可升版。
   - 有消失路徑：確認是上游移除或改名；決定保留 legacy 相容或移除，
     並在 manifest 標註。
2. 對照新版呼叫點逐一核對既有端點的請求欄位與回應解析
   （尤其 login type 分支、通訊錄形狀、heartbeat 欄位、審計形狀），
   差異先補契約測試再改實作。
3. 同步更新 `upstream/sources.json` 與 manifest `pinned`，
   契約測試會驗證兩者一致。
4. 跑完整驗證：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、
   `cargo test --lib`、整合測試（CI MySQL）、web lint/build。
5. 在上方矩陣新增一列（本專案版本 × 新上游版本 × 驗證方式），
   已知差異同步寫入 manifest `notes` 與本文件 partial／deviation 清單。
6. 發版說明揭露相容性變化與任何未驗證事項（例如未做真實用戶端實機驗證）。

CI 每次執行偵測腳本的 `--self-test`（fixture，不連網），確保偵測邏輯本身
不被改壞；對真實上游的掃描在升版時手動執行，避免 CI 依賴外部原始碼。

## 安全注意事項

- `/api/admin/settings/client-config`、`/api/admin/settings/client-bundle`、
  `/api/admin/settings/client-installer/windows` 與 `/api/client-config` 需
  `client-bundle:generate`；舊有僅授予 `settings:view` 的委派角色須由管理員
  另授此權限。非管理員即使可產製預設部署包，也不能覆寫 ID、Relay、API
  伺服器或 hbbs 公開金鑰。產製與設定下載會記錄主機摘要，不記錄 key。
- 品牌與 Relay 設定寫入、GeoIP refresh、hbbs key 設定，以及其他安全敏感的
  管理設定寫入限真管理員；一般委派 `settings:update`／`settings:relay_geo`
  權限不會授權這些操作。

- 審計上傳（`/api/audit/conn|file|alarm`）、heartbeat、sysinfo 依上游協定
  無認證，僅以設備 id／nonce／session_id 識別；`session_id` 為 u64 隨機值，
  視同能力憑證，請以防火牆或反向代理限制 API 來源，並避免在日誌中揭露
  含 session_id 的 URL。
- API token 必須明示權限範圍才能建立；空 scope 的既有 token 沿用建立者
  權限（legacy），建議撤銷重建。
- 錯誤回應不洩漏內部細節；未預期錯誤細節只寫入伺服器日誌，請控管日誌存取。

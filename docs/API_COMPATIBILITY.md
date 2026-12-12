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

- 審計上傳（`/api/audit/conn|file|alarm`）、heartbeat、sysinfo 依上游協定
  無認證，僅以設備 id／nonce／session_id 識別；`session_id` 為 u64 隨機值，
  視同能力憑證，請以防火牆或反向代理限制 API 來源，並避免在日誌中揭露
  含 session_id 的 URL。
- API token 必須明示權限範圍才能建立；空 scope 的既有 token 沿用建立者
  權限（legacy），建議撤銷重建。
- 錯誤回應不洩漏內部細節；未預期錯誤細節只寫入伺服器日誌，請控管日誌存取。

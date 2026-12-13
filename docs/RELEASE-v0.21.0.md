# Release v0.21.0 — 發版說明（安全修復版）

- 基底：main `v0.20.0`（commit `f8d9f71`）
- 分支：`security-fix-v0.21.0`
- 本檔隨版發布：第三輪 Code Review 要求「已知限制必須寫在 repo 內可隨版
  發布的檔案」，不得只寫在工作區外的審查文件。

## 發版流程（必照順序，見 review3-D R3-N3）

1. 合併本分支到 main。
2. **立即**打 `v0.21.0` tag（`docker-publish` 只在 tag push 時才推送版本
   標籤；合併後、打 tag 前，Compose／Zeabur 預設的 `v0.21.0` 映像在
   Docker Hub 上不存在，`docker compose up` 會因 `manifest unknown` 失敗）。
3. 等 `docker-publish` 跑完，以 `docker manifest inspect
   es94111/rustdesk-api:v0.21.0` 與 `es94111/rustdesk-web:v0.21.0` 驗證
   映像存在，再公告 Compose／Zeabur 可用。
4. `:latest` 只是「指向最新 main commit 的指標」，**不等於已發版版本**；
   部署一律用版本標籤或 digest，不得依賴 `:latest`。
5. GKE 的 api／web 映像仍為 `v0.14.1`（digest 已驗證）：發版時先以 Docker
   Hub 查得真正新版 digest，再同步改文字與 digest，切勿只改文字。

## 本版安全修復摘要

- 身分驗證：SAML 完整驗證（Conditions／Audience／Issuer／Destination／
  Recipient／InResponseTo／重放去重）、SAML 預綁定、OIDC `auth_time`
  新鮮度、LDAP 強制加密、TOTP／設定密鑰 AES-GCM 加密儲存與啟動遷移、
  API token 改 `rdt_<id>_<secret>` 單列查詢、登入鎖定前移、JWT 縮至
  1 小時＋登出撤銷（`token_version`）。
- 注入／RCE：建置產物伺服器端 ZIP 結構驗證（頂層安裝檔計數、可執行檔
  禁令、路徑穿越／symlink／解壓比上限）、GeoIP 下載白名單＋逐跳 DNS
  檢查、錄影配額預檢、SMTP CRLF、CLI guid 編碼。
- 前端：CSP／安全標頭、主題腳本外部化、登出統一走 `/api/logout`、
  邀請撤銷／寄送改邀請 id 定位、`/register` 不寫 access log、錄影改
  blob 播放。
- 基礎設施：CORS 預設不再是 `*`、Compose 預設綁 `127.0.0.1`＋TLS 反代
  （Caddy 範例）、容器非 root、映像固定版本、Dependabot 不再自動合併。
- 資料授權：群組／策略自我授權檢查、通訊錄唯讀隱藏 peer 密碼、部署
  票證預設綁定裝置、設定匯入 clamp、部署預設密碼不再明文回傳。

## 已知限制（已接受的偏差，合併前已揭露，不得宣稱為「已修」）

### 前端／Web

- **`/web/` Flutter（wasm）CSP 相容性未驗證（review3-C N-04）**：無真實
  `flutter build web` 產物可測，`/web/` 仍共用主控台同一條 CSP
 （`script-src 'self'`，未加 `'wasm-unsafe-eval'`）。wasm 建置可能無法
  載入；實測後若需放寬，只在 `/web/` location 另設 CSP，不要放寬主控台。
- **JWT 仍存 `localStorage`（C-01）**：本版以 TTL 縮至 1 小時＋登出撤銷＋
  CSP 緩解；HttpOnly cookie＋CSRF 架構改動延至 v0.22。
- **前端權限仍信任 `localStorage`（C-09）**：本版只做 403 明確提示，
  未改由 `/admin/me` 重新取得權限。
- **HSTS 依賴 repo 外 TLS 反代（C-05）**：本站明文 HTTP 不發 HSTS，
  HSTS 由 Caddy 範例（`deploy/compose/Caddyfile.example`）發送。
- **邀請連結本身仍是 `?token=`（C-07）**：預設 1 天、一次性；nginx 已關
  `/register` 與 `/register/` 的 access log，Caddy 範例以 `format filter`
  刪掉日誌 `uri` 欄位的 `token` 參數；但邀請連結若被轉貼，持有者仍可使用。

### 身分驗證

- **SAML Issuer 未設定時降級**：只要求 Issuer 非空並寫警告日誌；部署者
  應補設 `saml_idp_entity_id`（或填 metadata URL 自動填入）。Response
  Issuer 為空時仍放行。
- **SAML Destination／Recipient 強制必填、斷言有效期 ≤1 小時（R3-A9）**：
  SAML Core 中兩者本為選填屬性，部分 IdP 省略其一者升級後登入會全數被拒；
  部署前請以實際 IdP 驗證一次。
- **OIDC MFA 路徑不驗 `auth_time`（R3-A5，已接受）**：MFA 本身是當下完成
  的新鮮證明，MFA 完成後直接發 5 分鐘 `reauth_until`；與 N6 字面要求
  不完全一致，維護者接受此偏差。
- **金鑰輪換無自動化工具（R3-A10）**：流程見 `docs/KEY-ROTATION.md`——
  逐一重新設定整合密鑰、請使用者重新綁定 TOTP；切勿直接以新金鑰重跑
  啟動遷移（它只處理明文）。
- **API token 單元測試層級（R3-A6）**：含 `_` 的 secret round-trip 測試為
  parse／hash 層級，未做「建立 → 經 DB 立即驗證」的整合測試（需 MySQL）。
- JWT 縮至 1 小時：登出使同一使用者多裝置 JWT 同時失效（`token_version`
  全域遞增）；refresh token（rotation＋reuse detection）尚未做。
- 舊版 API token（Argon2、無 id）仍可登入，建議管理員刪除重建為 `rdt_` 格式。
- 失敗登入審計節流為同帳號 20 筆／分鐘；輪換使用者名稱仍可寫入，需
  全域速率限制（後續）。

### 建置產物／GeoIP

- **完整 Ed25519 工作站簽章／mTLS 延後（B-01）**：本版只做伺服器端 ZIP
  結構驗證。持建置 token 者仍可上傳「結構合法但內容惡意」的安裝包。
- **有效 MaxMind key 的重定向鏈未驗證（R-02）**：無有效 key 時回 401、
  0 跳；DB-IP 當月檔實測 200、0 跳。若上游日後跳到白名單外 CDN host，
  GeoIP 更新會 fail-closed 失敗。
- GeoIP DNS 檢查與實際連線是兩次獨立查詢，期間 DNS 變更仍有 TOCTOU；
  徹底消除需傳輸層攔截（後續）。

### 基礎設施／部署

- **api 最終映像 distroless digest 待補（D-M5）**：`api/Dockerfile`
  最終階段 `gcr.io/distroless/base-nossl-debian13:nonroot` 仍無 digest；
  本輪嘗試以 registry API 查詢時未獲核准執行（需負責人另行核准），
  故未補。發版前須以 `docker buildx imagetools inspect` 查得當時 digest
  再釘死，勿猜。Caddy 映像已釘 digest（`caddy:2.10.2-alpine@sha256:4c6e91c6…`，
  2026-12-13 以 Docker Hub API 查核）。
- **CI 未實跑（D-L1）**：`ci.yml` 改為優先用 repo secret
  `CI_MYSQL_PASSWORD`（建立指引見 `.github/workflows/ci.yml` 註解），
  未設時退回 run 唯一值（可預測，僅讓 CI 能跑）；GitHub
  Actions 未在本機跑過，合併後應跑一次確認整合測試能連上 MySQL。
- **readOnly／降權未實測（D-H3）**：API `readOnlyRootFilesystem`、受管
  core（hbbs／hbbr）`readOnlyRootFilesystem` 與 nginx worker 降權
  （`SETUID`／`SETGID`／`CHOWN`）只做程式碼確認，未在真實叢集實測；
  部署後請驗證 Pod 正常啟動。s6 core（`deploy/gke/workloads.yaml`）
  不適用 readOnly：s6-overlay 以 root 作 PID 1，需寫入 rootfs 內的
  執行期路徑（如 `/run/s6`），收斂須先實測其寫入路徑。
- **Zeabur hbbr 金鑰（R3-N1）**：hbbr 改以 `HBBS_PUBLIC_KEY` 模板變數
  傳 hbbs 公鑰驗證（hbbr 與 hbbs 為獨立 volume，`-k _` 會產生無關金鑰，
  故不可用）；部署者須將 hbbs 的 `id_ed25519.pub` 貼入該變數並重新部署
  hbbr，未填前中繼驗證未生效；Zeabur 中繼連線未實測。
- **GKE 錄影（R3-N2）**：GKE api 已掛載 `recordings-data` PVC
  （`/data/recordings`，10Gi，見 `deploy/gke/workloads.yaml` 與
  `deploy/gke-managed/recordings-data.yaml`）；部署時隨清單一起建立，
  未建 PVC 前錄影無法啟用。
- MySQL／s6 core 仍以 root 執行（entrypoint／s6 需 root 初始化），
  未驗證替代方案。
- cosign 簽章／provenance／SBOM 仍缺，列為 v0.21.0 之後待辦。

### 資料層

- **`peers.data` JSON 內設備密碼仍明文儲存（E-06）**：唯讀隱藏已做
  （level < 2 不回 `password`／`hash`），靜態加密需格式遷移，列為 v0.22。
- **錄影 `direction` 未驗證**：方向由上傳端自述，API 回傳
  `direction_verified: false`，前端標示「（未驗證）」；未來能與連線
  工作階段比對時再改為有條件的 true。
- **首次部署為 trust-on-first-use（R3-N2）**：對從未登記的設備，發票時
  明確提供的綁定是發票者自述，伺服器無信任錨可驗；建議全新設備的首次
  票證由管理員核發或走線下核准流程。已登記設備：發票時綁定與紀錄不符
  即 400（fail fast），`enroll` 時不符則回 `ID_TAKEN`。
- 錄影 `device_guid` 歸屬改用與 `peer_id` 相同的範圍檢查
  （`device_guid_in_scope`：擁有者、設備群組、擁有者使用者群組、
  `include_unassigned`），不再只認擁有者，見 review3-E R3-N4。

## 行為變更提醒

- `set_other_switches` 全量覆寫：`sso_jit_enabled` 未帶欄位時不再靜默
  重設（改為部分更新），其餘開關仍為全量覆寫語意。
- SAML 綁定：`create_saml_binding` 的 `idp_entity_id` 與設定值不同即 400；
  變更 IdP entityID 會使全部既有綁定失效，須重新綁定；解除綁定改以
  `identity_hash` 逐條解除（舊版以使用者為單位全刪）。
- 部署預設密碼：`clear_password=true` 與新密碼同時送出時回 400，
  請勿同時送出。
- 邀請列表不再回完整 token（只回前 8 字元前綴）；「複製連結」按鈕已
  移除，完整連結只在建立當下顯示一次。

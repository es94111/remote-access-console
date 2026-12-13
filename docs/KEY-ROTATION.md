# 加密金鑰輪換程序（SECRET_ENCRYPTION_KEY / JWT_SECRET）

> 對應第二輪 review2-A N5。TOTP 密鑰與 settings 內的整合密鑰
>（`smtp_pass`、`oidc_client_secret`、`ldap_bind_password`、`saml_cert`、
> `preset_password` 等）以 AES-256-GCM 加密儲存，格式 `enc:v1:`，金鑰來源見
> `api/src/secret.rs`。

## 金鑰來源（重要）

- 有設定 `SECRET_ENCRYPTION_KEY`（≥32 字元、不得與 `JWT_SECRET` 相同、
  不得為已知弱值）時，以專用金鑰加密；未設定或為空字串時由
  `JWT_SECRET` 衍生（域分離字串不同），空字串會在啟動 log 留警告。
  Compose／GKE／Zeabur 範本皆已接線此變數（選填）；金鑰必須寫在
  部署設定（`.env`／Secret／平台變數）內，備份時與資料庫一起保存，
  見 [UPGRADE_BACKUP_RESTORE.md](UPGRADE_BACKUP_RESTORE.md)。
- **輪換 `JWT_SECRET` 且未設定專用金鑰時，全部既有密文同時失效**：
  TOTP 使用者全部無法登入、SMTP/OIDC/LDAP/SAML 同時故障，
  解密失敗會寫警告日誌（`密鑰密文解密失敗`），密鑰值回空字串（fail-closed）。
  因此：輪換 JWT_SECRET 前，請先設定專用 `SECRET_ENCRYPTION_KEY`，
  或依下述程序先把密文遷移到新金鑰。

## 輪換程序（專用金鑰，建議流程）

1. 產生新金鑰：`openssl rand -hex 32`，記為 `NEW_KEY`；舊金鑰記為 `OLD_KEY`。
2. 停機（或至少停止 API 寫入新密鑰）：避免輪換期間新舊金鑰交叉寫入。
3. 以舊金鑰啟動一次遷移工具（尚未提供獨立 CLI 前，可用以下 SQL + 腳本
   概念）：對 `users.tfa_secret` / `tfa_pending_secret`、
   `settings`（`SECRET_SETTING_KEYS` 內的鍵）、`address_books.password`
   逐筆以舊金鑰解密、再以新金鑰加密後寫回。**切勿直接以新金鑰重跑
   `migrate_legacy_secrets`：它只處理明文，不處理舊金鑰密文。**
   實務上最簡單的替代流程：先把舊金鑰設為專用金鑰（若原本是 JWT 衍生），
   再依序重新設定各整合密鑰、請使用者重新綁定 TOTP——等同一次
   「重新設定」輪換，適用於密鑰數量少的部署。
4. 把環境變數改為 `NEW_KEY` 後重新啟動。
5. 驗證：管理員登入（TOTP 正常）、寄一封測試信、OIDC/SAML 測試連線。
   若任一密鑰解密失敗，日誌會出現 `密鑰密文解密失敗` 警告，
   該密鑰須重新設定（舊密文無法以新金鑰解密是預期行為）。
6. 舊金鑰在確認全部密鑰皆可解密後才可銷毀；輪換期間舊金鑰須保留，
   否則無法回退。

## 緊急情況：金鑰遺失

- 金鑰遺失 = 全部密文無法解密，無法復原。處理方式：
  - TOTP：管理員在後台為使用者停用 2FA 後，使用者重新綁定。
  - 整合密鑰：管理員在後台逐一重新設定（SMTP、OIDC、LDAP、SAML、部署預設密碼）。
  - 啟動時若 `SECRET_ENCRYPTION_KEY` 過短或與 `JWT_SECRET` 相同，
    API 會直接拒絕啟動（fail-closed），請修正環境變數後再啟動。

## 啟動遷移（明文 → 加密）

- v0.21.0 升級時，API 啟動後會自動把 DB 內既有明文 TOTP／設定密鑰
  一次性重加密（`secret::migrate_legacy_secrets`，見 `api/src/main.rs`）。
- 遷移失敗的筆數會寫警告日誌；該密鑰在遷移前視為未修復，
  管理員須重新設定、使用者須重新綁定 TOTP。
- 遷移後舊版明文讀取一律回空字串（fail-closed），不再原樣回傳。

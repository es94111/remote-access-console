# 工作階段錄影儲存

用戶端錄製的工作階段錄影可上傳到 API 伺服器集中保存，管理後台「工作階段錄影」
頁面可查詢、播放、下載與刪除，存取皆寫入主控台審計日誌。

> 上游用戶端 1.5.5 有無認證 chunk 上傳協定（`src/hbbs_http/record_upload.rs`），
> 但原廠 build 的 ENABLE 旗標無 setter、疑似不可達。本專案刻意不相容該協定
> （避免未認證大檔寫入），改定義下列需登入的上傳協定，
> 供受管用戶端或自有工具使用。官方 Server Pro 的日誌管理不含錄影檔案儲存，
> 本功能為本專案的延伸。

## 啟用與儲存位置

1. 錄影檔案存放在 API 容器內的 `RUSTDESK_RECORDING_DIR`（預設 `/data/recordings`，
   須為絕對路徑）。`docker-compose.yml` 已把主機 `./data/recordings` 掛載到該路徑；
   Kubernetes 等部署請自行掛載持久化磁碟（PVC）到相同路徑，否則容器重建後檔案遺失。
2. 功能**預設關閉**（fail-closed）：管理員到後台「工作階段錄影」頁啟用後才接受上傳。
   同頁可設定保存天數（0 = 不自動刪除，預設 30）、單檔上限（預設 512 MiB）與
   總容量上限（預設 10 GiB）。逾期錄影每小時自動清理；容量達上限時新上傳被拒絕
   （HTTP 413），不會自動刪除未逾期錄影。
3. 備份：錄影目錄與 MySQL 的 `session_recordings` 表需一起備份；只備份其一會
   出現無主檔案（24 小時後自動清理）或指向不存在檔案的紀錄（播放回 404，可手動刪除）。

## 上傳協定

`POST /api/record`，需帶使用者 JWT（`Authorization: Bearer <token>`，API token 不可上傳），
body 為錄影原始位元組（非 multipart）：

| 標頭 | 必填 | 說明 |
|---|---|---|
| `Content-Type` | 是 | `video/mp4` 或 `video/webm`，須與檔案內容一致（伺服器驗證魔術位元組） |
| `X-Recording-Device-Id` | 否 | 來源設備 guid；帶了就必須是上傳者自己的設備（管理員除外） |
| `X-Recording-Peer-Id` | 否 | 對端設備 ID（英數字、`-`、`_`，最長 64） |
| `X-Recording-Direction` | 否 | `incoming` 或 `outgoing` |
| `X-Recording-Filename` | 否 | 原始檔名，僅供後台顯示（會清理特殊字元），不影響儲存路徑 |

成功回 `201 {"id": "...", "size_bytes": N, "sha256": "..."}`。
未啟用回 403、未登入回 401、格式不符回 400、超過單檔或總容量上限回 413、
並行上傳過多（同時 4 支）回 429。

```bash
curl -X POST https://<api-server>/api/record \
  -H "Authorization: Bearer <user-jwt>" \
  -H "Content-Type: video/mp4" \
  -H "X-Recording-Device-Id: <device-guid>" \
  -H "X-Recording-Peer-Id: 123456789" \
  -H "X-Recording-Direction: outgoing" \
  --data-binary @session.mp4
```

## 後台權限與範圍

- `recordings:view`：查詢、播放、下載；`recordings:delete`：刪除；
  `recordings:manage`：啟用與保存／容量設定。管理員全權。
- 非管理員只看得到自己上傳、自己設備，或其管理角色群組範圍（設備群組／
  設備擁有者所屬使用者群組）內的錄影；範圍外的錄影一律回 404。
- 播放使用 5 分鐘短效簽章 URL（綁定錄影與使用者），每次存取仍回查權限與範圍；
  下載檔名由伺服器產生，內容帶 `nosniff` 與 CSP sandbox，原始檔名不會進入標頭。

## 安全設計

- 儲存檔名為伺服器產生的 UUID，原始檔名不參與路徑（防 path traversal）；
  讀取時驗證儲存檔名格式並確認實體路徑未經 symlink 跳出儲存目錄。
- 上傳串流寫入暫存檔，邊寫邊驗證大小上限與魔術位元組（防偽裝格式與超大檔）；
  總容量配額在資料庫交易內序列化檢查（防並行上傳超額塞爆磁碟）。
- 錄影目錄建立時權限 0700、檔案 0600（Unix）。請勿把儲存目錄放在 Web 伺服器
  可直接存取的路徑下；錄影只能經授權 API 存取。
- 上傳、播放、下載、刪除、設定變更與逾期清理皆寫入主控台審計
  （`recording_upload`／`recording_view`／`recording_download`／
  `recording_delete`／`recording_settings`／`recording_retention_cleanup`）。

# RustDesk Server 管理 CLI

對齊 RustDesk Server Pro 的 7 支管理腳本，純 Python 標準函式庫（`urllib`），無第三方依賴。
用 **API Token** 認證：在「設定 → API Token」頁建立 token，勾選對應資源的權限鍵。

## 快速開始

```bash
export RD_SERVER_URL=http://your-server:21114
export RD_API_TOKEN="<api_token>"

python scripts/admin-cli/users.py list
python scripts/admin-cli/devices.py list
python scripts/admin-cli/audits.py view --kind conn --limit 20
```

或在每支腳本用 `--url` / `--token` 指定：

```bash
python scripts/admin-cli/users.py --url http://server:21114 --token <token> add --name alice --password 'secret' --display-name "Alice"
```

## 腳本一覽

| 腳本 | 功能 | 需要的 token 權限 |
|---|---|---|
| `users.py` | 使用者 list/add/view/delete/enable/disable、群組、角色、2FA、IP 白名單、強制登出 | `users:list/create/delete/edit`、`users:manage_2fa`、`groups:list`、`devices:list` |
| `user_group.py` | 使用者群組 list/add/delete、跨群組存取規則 | `groups:list/update` |
| `device_group.py` | 設備群組 list/add/update/delete、設備群組存取規則 | `groups:list/update` |
| `devices.py` | 設備 list/view/delete/enable/disable/group/history、`--assign` | `devices:list/delete/enable_disable/update_group` |
| `ab.py` | 共享通訊錄 list/share/unshare/permissions/password | `ab:list`、`ab:share` |
| `strategies.py` | 策略 list/add/update/delete/assign/unassign/assignments/duplicate/catalog | `strategies:list/create/update/delete` |
| `audits.py` | 審計日誌查詢（`/api/audits/query`，`X-API-Token`）與 CSV 匯出 | `logs:view`（或舊 token 沿用建立者權限）、`audits:export` |

## 權限對照（token 建立時勾選）

- 資源權限鍵：`users:list/create/delete/edit`、`groups:list/update`、`devices:list/delete/enable_disable`、`strategies:list/create/update/delete`、`ab:list/share`、`logs:view`、`audits:export`、`api-tokens:manage`…
- 完整目錄可由管理員在網頁「設定 → API Token → 權限」勾選，或 `GET /api/admin/permissions/catalog` 取得。
- **空權限 token**（未勾選）只能查詢審計日誌（`audits.py view`），與舊版行為一致。

## 注意

- `audits.py view` 走 `X-API-Token`（與 `/api/audits/query` 同一入口），舊 token 也相容。
- 其他腳本走 `Authorization: Bearer`（Session extractor），token 需勾選對應資源權限。
- CSV 匯出（`audits.py export`）需 `audits:export` 權限。
- 設備 `--assign`（`devices.py assign`）對應官方 `rustdesk.exe --assign`，走 `/api/devices/cli`，token 需 `devices:update_group`。
- 停用的設備不會被 heartbeat/sysinfo 重新帶上線，也不會出現在可存取 peer 列表。

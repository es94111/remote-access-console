# RustDesk Server 管理 CLI

使用本專案的管理 API，僅需 Python 標準函式庫。
用 **API Token** 認證：在「設定 → API Token」頁建立 token，勾選對應資源的權限鍵。

## 快速開始

```bash
export RD_SERVER_URL=https://your-server.example.com
export RD_API_TOKEN="<api_token>"

python scripts/admin-cli/users.py list
python scripts/admin-cli/devices.py list
python scripts/admin-cli/audits.py view --kind conn --limit 20
```

或在每支腳本用 `--url` / `--token` 指定：

```bash
python scripts/admin-cli/users.py --url https://your-server.example.com --token <token> add --name alice --password 'secret' --display-name "Alice"
```

## 腳本一覽

| 腳本 | 功能 | 需要的 token 權限 |
|---|---|---|
| `users.py` | 使用者 list/add/view/delete/enable/disable、群組、角色、2FA、IP 白名單、強制登出 | `users:list/create/delete/edit`、`users:manage_2fa`、`groups:list`、`devices:list` |
| `user_group.py` | 使用者群組 list/add/delete、跨群組存取規則 | `groups:list/update` |
| `device_group.py` | 設備群組 list/add/update/delete、設備群組存取規則 | `groups:list/update` |
| `devices.py` | 設備 list/view/delete/enable/disable/group/history、`--assign` | `devices:list/delete/enable_disable/update_group` |
| `ab.py` | 共用通訊錄 list/add/rename/delete/import/共享/權限/密碼 | `ab:list`、`ab:share`、`ab:edit` |
| `strategies.py` | 策略 list/add/update/delete/assign/unassign/assignments/duplicate/catalog | `strategies:list/create/update/delete` |
| `roles.py` | 管理與控制角色的 list/add/update/delete/memberships/assign | `roles:list/edit`、`users:assign_role`、`control-roles:list/edit`、`users:assign_control_role` |
| `sessions.py` | 活動連線 list/disconnect、受控設備 enroll | `logs:view`、`sessions:disconnect`、`devices:enroll` |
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

## 受管模式範例

```bash
python3 scripts/admin-cli/sessions.py enroll --device target-01
python3 scripts/admin-cli/sessions.py list
python3 scripts/admin-cli/sessions.py disconnect --id <session-uuid>
python3 scripts/admin-cli/roles.py --kind control list
python3 scripts/admin-cli/audits.py view --kind conn --device target-01
```

設備部署票證有 10 分鐘效期且只能使用一次。若設備尚未建立，由主控台管理員核發第一張票證。審計與角色參數可用各子命令的 `--help` 查看。

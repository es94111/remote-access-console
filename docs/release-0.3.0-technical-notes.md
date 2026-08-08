# v0.3.0 技術異動筆記

日期：2026-08-08

- 管理角色新增權限 catalog API，React 介面以分組 checkbox 編輯逗號分隔的權限鍵，並補上角色更新流程。
- 新增 OIDC 設定、discovery 測試、OAuth redirect/callback、state CSRF 驗證、使用者自動建立，以及管理後台 SSO session 交接。
- 新增 LDAP/Active Directory 設定、連線測試、環境變數 fallback、帳密登入失敗後的 LDAP bind 驗證與首次登入自動建帳。
- 新增 strategies、user_strategies、device_strategies、device_group_strategies 資料表及 CRUD、catalog、assign/unassign API 與前端頁面。
- 新增 control_roles、user_control_roles 資料表、Default seed、12 權限三態 catalog、CRUD/assign API 與前端頁面。
- audit_logs 新增 note；新增 CSV export、note update、console audit upload、API token 建立/列出/撤銷與 token audit query。
- 新增 only_admin_can_view_logs、disable_accessible_devices、allow_share_ab_cross_group 設定與執行檢查。
- 通訊錄 JSON blob 新增 trash 陣列，delete peer 改軟刪，新增 list/restore/purge API 與回收站對話框。
- 新增 deployment preset 設定，devices/deploy 套用通訊錄名稱、標籤、alias、password、note。
- 新增整合測試覆蓋身分整合設定、策略/控制角色、CSV/API token、回收站、audit/console、其他開關及部署預設。
- 版本由 0.2.0 升至 0.3.0；README 與 .env.example 同步。

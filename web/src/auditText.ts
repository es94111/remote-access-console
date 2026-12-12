// 審計日誌的中文說明。
// 把後端回傳的 action（英文鍵）與 detail（原始 JSON）轉成可讀的中文描述，
// 避免在管理主控台直接暴露原始碼／原始 JSON。

/** 已知動作鍵 → 中文標籤 */
const ACTION_LABELS: Record<string, string> = {
  // conn
  new: '建立連線',
  close: '結束連線',
  login_failed: '登入失敗',
  // file
  remote_send: '遠端傳送檔案',
  remote_receive: '遠端接收檔案',
  client_upload: '用戶端上傳',
  // alarm（伺服器端產生）
  ip_whitelist: 'IP 白名單攔截',
  brute_force: '暴力破解偵測',
  // console — 使用者
  user_login: '登入主控台',
  user_create: '建立使用者',
  user_delete: '刪除使用者',
  user_disable: '停用使用者',
  user_enable: '啟用使用者',
  user_force_logout: '強制登出使用者',
  user_update_group: '變更使用者群組',
  user_update_role: '變更使用者角色',
  user_update_ip_whitelist: '變更 IP 白名單',
  // console — 設備
  device_delete: '刪除設備',
  device_disable: '停用設備',
  device_enable: '啟用設備',
  device_update_group: '變更設備群組',
  // console — 群組與跨群組存取
  group_create: '建立使用者群組',
  group_delete: '刪除使用者群組',
  group_access_add: '新增跨群組存取',
  group_access_remove: '移除跨群組存取',
  device_group_create: '建立設備群組',
  device_group_update: '更新設備群組',
  device_group_delete: '刪除設備群組',
  device_group_access_add: '新增設備群組存取',
  device_group_access_remove: '移除設備群組存取',
  // console — 角色與權限
  role_create: '建立管理角色',
  role_delete: '刪除管理角色',
  role_update: '更新管理角色',
  control_role_create: '建立控制角色',
  control_role_delete: '刪除控制角色',
  control_role_update: '更新控制角色',
  control_role_assign: '指派控制角色',
  // console — 設定
  settings_update: '更新設定',
  settings_audit_retention: '變更日誌保留天數',
  settings_deployment_preset: '更新部署預設',
  settings_login_policy: '更新登入策略',
  settings_other: '更新其他設定',
  settings_smtp: '更新 SMTP 設定',
  settings_tfa_enforced: '變更 2FA 強制設定',
  settings_relay: '更新中繼伺服器設定',
  settings_relay_geo: '更新地理位置中繼 GeoIP 庫',
  settings_oidc: '更新 OIDC 設定',
  settings_ldap: '更新 LDAP 設定',
  // console — 通訊錄
  ab_set_password: '設定通訊錄密碼',
  ab_share: '共享通訊錄',
  ab_unshare: '取消共享通訊錄',
  // console — API Token
  api_token_create: '建立 API Token',
  api_token_delete: '刪除 API Token',
  // console — 邀請
  invite_create: '建立邀請',
  invite_revoke: '撤銷邀請',
  // console — 策略
  strategy_create: '建立策略',
  strategy_delete: '刪除策略',
  strategy_update: '更新策略',
  strategy_assign: '指派策略',
  strategy_unassign: '取消指派策略',
  strategy_duplicate: '複製策略',
  // console — 錄影
  recording_upload: '上傳錄影',
  recording_view: '播放錄影',
  recording_download: '下載錄影',
  recording_delete: '刪除錄影',
  recording_settings: '變更錄影設定',
  recording_retention_cleanup: '錄影保存期限清理',
  // console — 2FA
  tfa_enable: '啟用 2FA',
  tfa_disable: '停用 2FA',
  tfa_backup_codes: '產生 2FA 備用碼',
};

/** alarm_<typ> 的警示類型翻譯（對應官方 AlarmAuditType） */
const ALARM_TYPES: Record<number, string> = {
  0: 'IP 白名單外存取嘗試',
  1: '連續 30 次以上存取嘗試',
  2: '一分鐘內多次存取嘗試',
  6: 'IPv6 前綴連續存取嘗試',
  7: '終端機 OS 登入退避',
  8: '終端機 OS 登入並發',
  9: '連線範圍違規',
  10: 'ID 白名單外存取嘗試',
};

/** 把動作鍵翻譯成中文；未知鍵保留原值。 */
export function translateAction(kind: string, action: string): string {
  if (kind === 'alarm') {
    const m = /^alarm_(\d+)$/.exec(action);
    if (m) return ALARM_TYPES[Number(m[1])] ?? `警示（類型 ${m[1]}）`;
  }
  return ACTION_LABELS[action] ?? action;
}

/** 位元組 → 可讀大小 */
function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
  return `${(bytes / 1024 / 1024 / 1024).toFixed(1)} GB`;
}

/** 解析 detail 內層的 JSON 字串（file/alarm 的 info 欄位）。 */
function parseNested(value: unknown): unknown {
  if (typeof value !== 'string') return value;
  try {
    return JSON.parse(value);
  } catch {
    return value;
  }
}

/** 把 detail（原始 JSON）轉成中文描述；無法解析時回傳 null 由呼叫端處理。 */
function describeDetail(kind: string, action: string, detail: string): string | null {
  // 伺服器端產生的純文字 detail（英文），直接翻譯
  if (action === 'ip_whitelist') {
    const m = /Login from (.+) denied for user '(.+)'/.exec(detail);
    if (m) return `來源 IP ${m[1]} 不在白名單，已拒絕帳號「${m[2]}」登入`;
  }
  if (action === 'brute_force') {
    const m = /user '(.+)'/.exec(detail);
    if (m) return `帳號「${m[1]}」在短時間內多次登入失敗`;
  }
  if (action === 'login_failed') {
    const m = /username=(.+)/.exec(detail);
    if (m) return `帳號「${m[1]}」登入失敗`;
  }

  // 主控台操作與暴力破解擴充警示的 detail 是伺服器直接寫入的中文描述，原樣顯示
  if (kind === 'console') return detail;
  if (action === 'brute_force_30' || action === 'brute_force_1h') return detail;

  let parsed: unknown;
  try {
    parsed = JSON.parse(detail);
  } catch {
    return null;
  }
  if (typeof parsed !== 'object' || parsed === null) return null;
  const p = parsed as Record<string, unknown>;

  const parts: string[] = [];

  if (kind === 'conn') {
    if (typeof p.ip === 'string') parts.push(`來源 IP ${p.ip}`);
    if (typeof p.conn_id === 'number') parts.push(`連線 ID ${p.conn_id}`);
    if (typeof p.session_id === 'string' && p.session_id) parts.push(`工作階段 ${p.session_id}`);
    if (typeof p.conn_audit_ref === 'string' && p.conn_audit_ref) parts.push(`關聯連線 ${p.conn_audit_ref}`);
  } else if (kind === 'file') {
    if (typeof p.path === 'string' && p.path) parts.push(`路徑 ${p.path}`);
    const info = parseNested(p.info) as Record<string, unknown> | null;
    if (info && typeof info === 'object') {
      if (typeof info.name === 'string' && info.name) parts.push(`對端 ${info.name}`);
      if (typeof info.ip === 'string') parts.push(`來源 IP ${info.ip}`);
      if (typeof info.num === 'number') parts.push(`共 ${info.num} 個檔案`);
      if (Array.isArray(info.files) && info.files.length > 0) {
        const names = info.files
          .map((f) => (Array.isArray(f) ? f[0] : undefined))
          .filter((n): n is string => typeof n === 'string' && n.length > 0)
          .join('、');
        if (names) parts.push(`檔案：${names}`);
        const total = info.files.reduce((sum, f) => sum + (Array.isArray(f) && typeof f[1] === 'number' ? f[1] : 0), 0);
        if (total > 0) parts.push(`合計 ${formatSize(total)}`);
      }
    }
  } else if (kind === 'alarm') {
    const info = parseNested(p.info) as Record<string, unknown> | null;
    if (info && typeof info === 'object') {
      if (typeof info.ip === 'string') parts.push(`來源 IP ${info.ip}`);
      if (typeof info.id === 'string' && info.id) parts.push(`設備 ${info.id}`);
      if (typeof info.name === 'string' && info.name) parts.push(`名稱 ${info.name}`);
      if (typeof info.conn_type === 'string' && info.conn_type) parts.push(`連線類型 ${info.conn_type}`);
      if (typeof info.message === 'string' && info.message) parts.push(info.message);
    }
    if (typeof p.username === 'string' && p.username) parts.push(`帳號 ${p.username}`);
  } else if (kind === 'console') {
    if (typeof p.note === 'string' && p.note) parts.push(`備註 ${p.note}`);
  }

  return parts.length > 0 ? parts.join('、') : null;
}

/** 日誌類型 → 中文標籤 */
const KIND_LABELS: Record<string, string> = {
  conn: '連線',
  file: '檔案傳輸',
  alarm: '警示',
  console: '主控台操作',
};

/** 把日誌類型翻譯成中文；未知類型保留原值。 */
export function translateKind(kind: string): string {
  return KIND_LABELS[kind] ?? kind;
}

/** 對外主函式：回傳 (動作中文, 內容中文)。內容無法翻譯時以通用訊息代替，不顯示原始 JSON。 */
export function auditText(kind: string, action: string, detail: string | null): { action: string; detail: string } {
  const actionText = translateAction(kind, action);
  if (!detail) return { action: actionText, detail: '—' };
  const detailText = describeDetail(kind, action, detail);
  return { action: actionText, detail: detailText ?? '（無法顯示的詳細內容）' };
}

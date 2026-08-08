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
  // console
  settings_update: '更新設定',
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
  return { action: actionText, detail: detailText ?? '（無法解析的詳細資料）' };
}

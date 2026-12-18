// 管理 API client。token 存 localStorage。

const TOKEN_KEY = 'rustdesk_admin_token';
const PERMS_KEY = 'rustdesk_admin_perms';
const IS_ADMIN_KEY = 'rustdesk_admin_is_admin';
const NAME_KEY = 'rustdesk_admin_name';
const TIMEZONE_KEY = 'rustdesk_admin_timezone';
const SESSION_CHANGE_EVENT = 'rustdesk-session-change';

function notifySessionChanged() {
  window.dispatchEvent(new Event(SESSION_CHANGE_EVENT));
}

export function getToken(): string | null {
  return localStorage.getItem(TOKEN_KEY);
}
export function setToken(t: string | null) {
  if (t) localStorage.setItem(TOKEN_KEY, t);
  else localStorage.removeItem(TOKEN_KEY);
  notifySessionChanged();
}

/** Subscribe to login changes made in this tab or another browser tab. */
export function subscribeSessionChanged(callback: () => void) {
  const onStorage = (event: StorageEvent) => {
    if ([TOKEN_KEY, PERMS_KEY, IS_ADMIN_KEY].includes(event.key || '')) callback();
  };
  window.addEventListener(SESSION_CHANGE_EVENT, callback);
  window.addEventListener('storage', onStorage);
  return () => {
    window.removeEventListener(SESSION_CHANGE_EVENT, callback);
    window.removeEventListener('storage', onStorage);
  };
}

/** Subscribe to timezone preference changes. */
export function subscribeTimezone(callback: () => void) {
  const onStorage = (event: StorageEvent) => {
    if (event.key === TIMEZONE_KEY) callback();
  };
  window.addEventListener(SESSION_CHANGE_EVENT, callback);
  window.addEventListener('storage', onStorage);
  return () => {
    window.removeEventListener(SESSION_CHANGE_EVENT, callback);
    window.removeEventListener('storage', onStorage);
  };
}

export function getSessionSnapshot(): string {
  return getToken() || '';
}

export function getPerms(): string[] {
  try {
    return JSON.parse(localStorage.getItem(PERMS_KEY) || '[]');
  } catch {
    return [];
  }
}
export function getIsAdmin(): boolean {
  return localStorage.getItem(IS_ADMIN_KEY) === '1';
}
/** 目前登入者的顯示名稱，用於側邊欄標示身分。 */
export function getUserName(): string {
  return localStorage.getItem(NAME_KEY) || '';
}
/** 目前登入者的時區偏好（IANA 名稱）；空字串 = 未設定，以瀏覽器預設時區顯示。 */
export function getTimezone(): string {
  return localStorage.getItem(TIMEZONE_KEY) || '';
}
/** 寫入時區偏好並通知訂閱者（供 useTimezone 重新渲染）。 */
export function setTimezoneLocal(tz: string) {
  if (tz) localStorage.setItem(TIMEZONE_KEY, tz);
  else localStorage.removeItem(TIMEZONE_KEY);
  notifySessionChanged();
}
export function setSession(user: { is_admin: boolean; permissions: string[]; name?: string; display_name?: string; timezone?: string }) {
  localStorage.setItem(IS_ADMIN_KEY, user.is_admin ? '1' : '0');
  localStorage.setItem(PERMS_KEY, JSON.stringify(user.permissions || []));
  localStorage.setItem(NAME_KEY, user.display_name || user.name || '');
  // 伺服器端偏好為準：有回傳（含空字串）就同步寫入 localStorage；沒回傳（舊版伺服器）則不動。
  if (user.timezone !== undefined) {
    if (user.timezone) localStorage.setItem(TIMEZONE_KEY, user.timezone);
    else localStorage.removeItem(TIMEZONE_KEY);
  }
}
export function clearSession() {
  localStorage.removeItem(TOKEN_KEY);
  localStorage.removeItem(PERMS_KEY);
  localStorage.removeItem(IS_ADMIN_KEY);
  localStorage.removeItem(NAME_KEY);
  localStorage.removeItem(TIMEZONE_KEY);
  notifySessionChanged();
}

/// 共用登出（review2-C N-03）：先通知後端撤銷 JWT（POST /api/logout，
/// 後端遞增 token_version），再清本機 session、導向登入頁。
/// 舊版 `void fetch(...)` 後立即整頁導向，瀏覽器可能在 unload 時取消
/// 進行中的請求，撤銷能否抵達後端全憑競態；改為 `await` 並加
/// `keepalive: true`，失敗也不阻擋本機登出（後端登出失敗時 token 仍會
/// 在 1 小時 TTL 後過期）。App.tsx 與 AccountSecurity 的登出路徑皆走此函式。
export async function logoutAndRedirect() {
  const token = getToken();
  try {
    await fetch('/api/logout', {
      method: 'POST',
      headers: {
        'Content-Type': 'application/json',
        ...(token ? { Authorization: `Bearer ${token}` } : {}),
      },
      body: '{}',
      keepalive: true,
      // R3-N1：/api/logout 卡住時登出頁面會凍住（await 在 clearSession
      // 之前）。5 秒超時後仍清 session、仍導向；token 仍在 1 小時 TTL
      // 後過期，與後端登出失敗的處理一致。
      signal: AbortSignal.timeout(5000),
    });
  } catch {
    // 後端登出失敗不阻擋本機登出。
  }
  clearSession();
  window.location.href = '/login';
}

async function request<T>(path: string, options: RequestInit = {}): Promise<T> {
  const token = getToken();
  const headers: Record<string, string> = {
    'Content-Type': 'application/json',
    ...(token ? { Authorization: `Bearer ${token}` } : {}),
    ...(options.headers as Record<string, string>),
  };
  const res = await fetch(`/api${path}`, { ...options, headers });
  const data = await res.json().catch(() => null);

  if (!res.ok) {
    const msg = data?.error || (res.status === 502
      ? '服務暫時無法回應（HTTP 502）。請確認 API 服務已更新並查看伺服器日誌。'
      : `HTTP ${res.status}`);
    if (res.status === 401) clearSession(); // token 失效
    throw new Error(msg);
  }
  return data as T;
}

// ---------- 類型 ----------

export interface User {
  guid: string;
  name: string;
  display_name: string;
  avatar: string;
  email: string;
  note: string | null;
  is_admin: boolean;
  status: number; // 0=disabled,1=normal
  tfa_enabled: boolean;
  tfa_expired: boolean;
  email_verified: boolean;
  group_id: number | null;
  group_name: string | null;
  role_id: number | null;
  token_version: number;
  ip_whitelist: string | null;
  timezone: string;
  email_2fa_enabled: boolean;
}

export interface ManagedSession {
  id: string;
  target_device: string;
  target_name: string;
  controller_name: string | null;
  source_ip: string;
  transport: string | null;
  controller_via: string;
  state: string;
  created_at: string;
}

export interface Device {
  guid: string;
  name: string;
  owner_user_id: number | null;
  os: string;
  platform: string;
  last_online: string | null;
  note: string | null;
  status: number;
  device_group_id: number | null;
  device_group_name: string | null;
  device_username: string;
  managed?: boolean;
  managed_strategy_applied?: boolean;
}

export interface UserGroup {
  guid: string;
  name: string;
  note: string | null;
  member_count: number;
}

export interface DeviceGroup {
  guid: string;
  name: string;
  note: string | null;
  device_count: number;
  relay_region: string;
}

export interface GroupAccess {
  id: number;
  from_group_guid: string;
  from_group_name: string;
  to_group_guid: string;
  to_group_name: string;
}

export interface DeviceGroupAccess {
  id: number;
  device_group_guid: string;
  device_group_name: string;
  target_type: string; // user/group
  target_guid: string;
  target_name: string;
}

export interface AuditLog {
  id: number;
  created_at: string;
  user_id: number | null;
  device_id: number | null;
  kind: string;
  action: string;
  detail: string | null;
  note: string | null;
  user_name: string | null;
  device_name: string | null;
  controller_name: string | null;
  source_device: string | null;
  target_device: string | null;
  source_ip: string | null;
  primary_auth: number | null;
  two_factor: number | null;
  connection_state: string | null;
  connection_ref: string | null;
}

export type AuditFilters = Partial<Record<'device' | 'operator' | 'source_ip' | 'primary_auth' | 'connection_state', string>>;

function auditFilterParams(filters: AuditFilters) {
  return new URLSearchParams(Object.entries(filters).filter((entry) => entry[1].trim()));
}

/** 登入回應：成功為 type:"access_token"，2FA 續接為 type:"tfa_required"（無 token）。 */
export interface AdminLoginResp {
  access_token?: string;
  type?: string;
  user?: { name: string; display_name: string; is_admin: boolean; permissions: string[]; timezone?: string };
}

// ---------- 管理端點 ----------

export const api = {
  loginOptions() {
    return request<{ login: string[]; oauth: boolean; email_code: boolean; saml: boolean }>('/admin/login-options');
  },
  adminLogin(username: string, password: string, tfaCode?: string, verificationCode?: string) {
    return request<AdminLoginResp>('/admin/login', {
      method: 'POST',
      body: JSON.stringify({ username, password, tfaCode, verificationCode }),
    });
  },
  /** SAML 登入後 TOTP 續接：以後端發的 secret + 驗證碼走一般 /login 續接。 */
  samlMfaLogin(secret: string, username: string, tfaCode: string) {
    return request<AdminLoginResp>('/login', {
      method: 'POST',
      body: JSON.stringify({ type: 'email_code', secret, tfaCode, username, id: 'saml', uuid: 'saml' }),
    });
  },
  myTfa() {
    return request<{ enabled: boolean; sso_reauthenticated: boolean }>('/admin/me/tfa');
  },
  prepareMyTfa(proof: string) {
    return request<{ secret: string; otpauth_uri: string }>('/admin/me/tfa/prepare', { method: 'POST', body: JSON.stringify({ proof }) });
  },
  confirmMyTfa(code: string) {
    return request<{ codes: string[] }>('/admin/me/tfa/confirm', { method: 'POST', body: JSON.stringify({ code }) });
  },
  disableMyTfa(proof: string) {
    return request<void>('/admin/me/tfa', { method: 'DELETE', body: JSON.stringify({ proof }) });
  },

  listUsers() {
    return request<{ users: User[] }>('/users');
  },
  createUser(body: { name: string; password: string; email?: string; display_name?: string; is_admin?: boolean }) {
    return request<{ guid: string }>('/users', { method: 'POST', body: JSON.stringify(body) });
  },
  deleteUser(guid: string) {
    return request<unknown>(`/users/${guid}`, { method: 'DELETE' });
  },
  setUserStatus(guid: string, action: 'disable' | 'enable') {
    return request<unknown>(`/users/${guid}/${action}`, { method: 'POST', body: '{}' });
  },
  setEmail2fa(guid: string, enabled: boolean) {
    return request<{ enabled: boolean }>(`/users/${guid}/email-2fa`, { method: 'POST', body: JSON.stringify({ enabled }) });
  },
  assignUserGroup(guid: string, group_guid: string) {
    return request<unknown>(`/users/${guid}/group`, { method: 'POST', body: JSON.stringify({ group_guid }) });
  },
  forceLogout(guid: string) {
    return request<unknown>(`/users/${guid}/force-logout`, { method: 'POST', body: '{}' });
  },
  assignUserRole(guid: string, role_guid: string) {
    return request<unknown>(`/users/${guid}/role`, { method: 'POST', body: JSON.stringify({ role_guid }) });
  },
  listUserRoles(guid: string) {
    return request<{ role_guids: string[] }>(`/users/${guid}/admin-roles`);
  },
  setUserRoles(guid: string, role_guids: string[]) {
    return request<unknown>(`/users/${guid}/admin-roles`, { method: 'POST', body: JSON.stringify({ role_guids }) });
  },
  assignDevicesToUser(guid: string, device_guids: string[]) {
    return request<{ assigned: number }>(`/users/${guid}/assign-devices`, { method: 'POST', body: JSON.stringify({ device_guids }) });
  },
  setIpWhitelist(guid: string, whitelist: string) {
    return request<unknown>(`/users/${guid}/ip-whitelist`, { method: 'POST', body: JSON.stringify({ whitelist }) });
  },

  listDevices(q?: string) {
    return request<{ devices: Device[] }>(`/devices${q ? `?q=${encodeURIComponent(q)}` : ''}`);
  },
  // R2-N6：核發部署票證可帶裝置綁定（device_uuid / public_key，base64）。
  // 未帶時後端自動綁定已登記裝置；全新設備僅管理員可核發無綁定票證。
  issueEnrollment(device_id: string, allow_guest: boolean, binding?: { device_uuid?: string; public_key?: string }) {
    return request<{ token: string; device_id: string; expires_in: number; bound: boolean }>('/admin/device-enrollment', { method: 'POST', body: JSON.stringify({ device_id, allow_guest, ...binding }) });
  },
  listManagedSessions() {
    return request<ManagedSession[]>('/admin/sessions');
  },
  disconnectManagedSession(id: string) {
    return request<{ state: string }>('/admin/sessions/' + encodeURIComponent(id) + '/disconnect', { method: 'POST' });
  },
  deleteDevice(guid: string) {
    return request<unknown>(`/devices/${guid}`, { method: 'DELETE' });
  },
  setDeviceStatus(guid: string, action: 'disable' | 'enable') {
    return request<unknown>(`/devices/${guid}/${action}`, { method: 'POST', body: '{}' });
  },
  assignDeviceGroup(guid: string, group_guid: string) {
    return request<unknown>(`/devices/${guid}/group`, { method: 'POST', body: JSON.stringify({ group_guid }) });
  },

  listAudits(kind: 'conn' | 'file' | 'alarm' | 'console', filters: AuditFilters = {}) {
    const query = auditFilterParams(filters);
    return request<{ logs: AuditLog[] }>(`/audits/${kind}?${query}`);
  },
  setAuditNote(id: number, note: string) {
    return request<{ id: number; note: string }>(`/audits/${id}/note`, { method: 'POST', body: JSON.stringify({ note }) });
  },
  /** 下載稽核 CSV（blob）。 */
  async exportAuditsCsv(kind: 'conn' | 'file' | 'alarm' | 'console', limit = 1000, offset = 0, filters: AuditFilters = {}) {
    const token = getToken();
    const query = auditFilterParams(filters);
    query.set('limit', String(limit));
    query.set('offset', String(offset));
    const res = await fetch(`/api/audits/export/${kind}?${query}`, {
      headers: token ? { Authorization: `Bearer ${token}` } : {},
    });
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    return res.blob();
  },

  // 其他開關
  getOtherSwitches() {
    return request<OtherSwitches>('/admin/settings/other');
  },
  setOtherSwitches(body: OtherSwitches) {
    return request<OtherSwitches>('/admin/settings/other', { method: 'POST', body: JSON.stringify(body) });
  },

  // API Token
  listApiTokens() {
    return request<ApiToken[]>('/admin/api-tokens');
  },
  createApiToken(name: string, permissions?: string[], expires_at?: string) {
    return request<{ guid: string; name: string; token: string; permissions: string }>('/admin/api-tokens', {
      method: 'POST',
      body: JSON.stringify({ name, permissions, expires_at }),
    });
  },
  deleteApiToken(guid: string) {
    return request<unknown>(`/admin/api-tokens/${guid}`, { method: 'DELETE' });
  },

  listAbProfiles() {
    return request<Array<{ guid: string; name: string; owner_user_id: number | null; is_shared: boolean; is_named_shared: boolean }>>('/admin/ab/all');
  },
  createSharedBook(name: string) {
    return request<unknown>('/admin/ab', { method: 'POST', body: JSON.stringify({ name }) });
  },
  renameSharedBook(guid: string, name: string) {
    return request<void>(`/admin/ab/${guid}`, { method: 'PATCH', body: JSON.stringify({ name }) });
  },
  deleteSharedBook(guid: string) {
    return request<void>(`/admin/ab/${guid}`, { method: 'DELETE' });
  },
  importSharedBookDevices(guid: string, device_ids: string[]) {
    return request<{ imported: number; skipped: number }>(`/admin/ab/${guid}/peers/import`, { method: 'POST', body: JSON.stringify({ device_ids }) });
  },

  // 儀表板
  dashboardStats() {
    return request<DashboardStats>('/admin/dashboard/stats');
  },

  // 管理角色
  listRoles() {
    return request<AdminRole[]>('/admin/roles');
  },
  createRole(body: { name: string; perms: string; role_type?: string; scope?: RoleScope }) {
    return request<{ guid: string }>('/admin/roles', { method: 'POST', body: JSON.stringify(body) });
  },
  updateRole(guid: string, body: { name: string; perms: string; role_type?: string; scope?: RoleScope }) {
    return request<unknown>(`/admin/roles/${guid}`, { method: 'POST', body: JSON.stringify(body) });
  },
  deleteRole(guid: string) {
    return request<unknown>(`/admin/roles/${guid}`, { method: 'DELETE' });
  },
  listPermCatalog() {
    return request<PermCatalog>('/admin/permissions/catalog');
  },

  // 2FA 管理
  tfaStatus(guid: string) {
    return request<{ guid: string; enabled: boolean; expired: boolean; email: string }>(`/admin/users/${guid}/tfa`);
  },
  tfaGenerate(guid: string) {
    return request<{ secret: string; otpauth_uri: string }>(`/admin/users/${guid}/tfa/generate`, { method: 'POST', body: '{}' });
  },
  tfaEnable(guid: string, code: string) {
    return request<unknown>(`/admin/users/${guid}/tfa/enable`, { method: 'POST', body: JSON.stringify({ code }) });
  },
  tfaDisable(guid: string) {
    return request<unknown>(`/admin/users/${guid}/tfa/disable`, { method: 'POST', body: '{}' });
  },

  // 共享通訊錄權限
  listAbPermissions(guid: string) {
    return request<Array<{ share_type: string; perm: string; target_id: number | null; target_name: string | null }>>(`/admin/ab/${guid}/permissions`);
  },
  shareAb(guid: string, body: { share_type: string; target: string; perm: string }) {
    return request<unknown>(`/admin/ab/${guid}/share`, { method: 'POST', body: JSON.stringify(body) });
  },
  unshareAb(guid: string, body: { share_type: string; target: string; perm: string }) {
    return request<unknown>(`/admin/ab/${guid}/unshare`, { method: 'POST', body: JSON.stringify(body) });
  },

  // 群組與跨群組存取
  listUserGroups() {
    return request<UserGroup[]>('/admin/groups/users');
  },
  createUserGroup(body: { name: string; note?: string }) {
    return request<{ guid: string }>('/admin/groups/users', { method: 'POST', body: JSON.stringify(body) });
  },
  deleteUserGroup(guid: string) {
    return request<unknown>(`/admin/groups/users/${guid}`, { method: 'DELETE' });
  },
  listDeviceGroups() {
    return request<DeviceGroup[]>('/admin/groups/devices');
  },
  createDeviceGroup(body: { name: string; note?: string; relay_region?: string }) {
    return request<{ guid: string }>('/admin/groups/devices', { method: 'POST', body: JSON.stringify(body) });
  },
  updateDeviceGroup(guid: string, body: { name: string; note?: string; relay_region?: string }) {
    return request<unknown>(`/admin/groups/devices/${guid}`, { method: 'PUT', body: JSON.stringify(body) });
  },
  deleteDeviceGroup(guid: string) {
    return request<unknown>(`/admin/groups/devices/${guid}`, { method: 'DELETE' });
  },
  listGroupAccess() {
    return request<GroupAccess[]>('/admin/groups/access');
  },
  addGroupAccess(body: { from_group_guid: string; to_group_guid: string }) {
    return request<unknown>('/admin/groups/access', { method: 'POST', body: JSON.stringify(body) });
  },
  removeGroupAccess(body: { from_group_guid: string; to_group_guid: string }) {
    return request<unknown>('/admin/groups/access', { method: 'DELETE', body: JSON.stringify(body) });
  },

  // 全域設定
  getAuditRetention() {
    return request<{ audit_retention_days: number }>('/admin/settings/audit-retention');
  },
  setAuditRetention(days: number) {
    return request<{ audit_retention_days: number }>('/admin/settings/audit-retention', { method: 'POST', body: JSON.stringify({ days }) });
  },

  // TOTP 強制
  getTfaEnforced() {
    return request<{ tfa_enforced: boolean }>('/admin/settings/tfa-enforced');
  },
  setTfaEnforced(tfa_enforced: boolean) {
    return request<{ tfa_enforced: boolean }>('/admin/settings/tfa-enforced', { method: 'POST', body: JSON.stringify({ tfa_enforced }) });
  },

  // 登入策略
  getLoginPolicy() {
    return request<LoginPolicy>('/admin/settings/login-policy');
  },
  setLoginPolicy(policy: LoginPolicy) {
    return request<LoginPolicy>('/admin/settings/login-policy', { method: 'POST', body: JSON.stringify(policy) });
  },

  // SMTP
  getSmtpConfig() {
    return request<SmtpConfig>('/admin/settings/smtp');
  },
  setSmtpConfig(body: SmtpConfigSet) {
    return request<unknown>('/admin/settings/smtp', { method: 'POST', body: JSON.stringify(body) });
  },
  testSmtp(to?: string) {
    return request<{ sent: boolean; to: string; email_id?: string }>('/admin/settings/smtp/test', { method: 'POST', body: JSON.stringify({ to: to || '' }) });
  },
  listEmailLogs() {
    return request<{ logs: EmailLog[] }>('/admin/settings/emails');
  },
  emailLogStatus(id: number) {
    return request<EmailLogStatus>(`/admin/settings/emails/${id}/status`);
  },

  // 中繼伺服器設定
  getRelayConfig() {
    return request<RelayConfig>('/admin/settings/relay');
  },
  setRelayConfig(servers: RelayServer[]) {
    return request<RelayConfig>('/admin/settings/relay', { method: 'POST', body: JSON.stringify({ servers }) });
  },
  getRelayGeoipStatus() {
    return request<RelayGeoipStatus>('/admin/settings/relay/geoip-status');
  },
  refreshRelayGeoip() {
    return request<{ ok: boolean; source: string }>('/admin/settings/relay/refresh-geoip', { method: 'POST', body: '{}' });
  },

  // OIDC
  getOidcConfig() {
    return request<OidcConfig>('/admin/settings/oidc');
  },
  setOidcConfig(body: OidcConfigSet) {
    return request<unknown>('/admin/settings/oidc', { method: 'POST', body: JSON.stringify(body) });
  },
  testOidc() {
    return request<{ ok: boolean; issuer: string; authorization_endpoint: string; token_endpoint: string; userinfo_endpoint: string }>('/admin/settings/oidc/test', { method: 'POST', body: '{}' });
  },

  // LDAP
  getLdapConfig() {
    return request<LdapConfig>('/admin/settings/ldap');
  },
  setLdapConfig(body: LdapConfigSet) {
    return request<unknown>('/admin/settings/ldap', { method: 'POST', body: JSON.stringify(body) });
  },
  testLdap() {
    return request<{ ok: boolean }>('/admin/settings/ldap/test', { method: 'POST', body: '{}' });
  },

  // 使用者邀請
  listInvites() {
    return request<Invite[]>('/admin/invites');
  },
  createInvite(body: { name: string; email?: string; is_admin?: boolean }) {
    return request<{ token: string; link: string; name: string; expires_at: string }>('/admin/invites', { method: 'POST', body: JSON.stringify(body) });
  },
  // review2-A N11 / review2-C N-08：撤銷／寄送以邀請 id 定位，token 不進 URL。
  sendInvite(id: number) {
    return request<{ mail_state: string }>(`/admin/invites/${id}/send`, { method: 'POST' });
  },
  revokeInvite(id: number) {
    return request<unknown>(`/admin/invites/${id}`, { method: 'DELETE' });
  },

  // 2FA 備用碼
  generateBackupCodes(guid: string) {
    return request<{ codes: string[] }>(`/admin/users/${guid}/tfa/backup-codes`, { method: 'POST', body: '{}' });
  },

  // 策略
  listStrategies() {
    return request<Strategy[]>('/admin/strategies');
  },
  getStrategyCatalog() {
    return request<unknown>('/admin/strategies/catalog', { signal: AbortSignal.timeout(5000) });
  },
  createStrategy(body: { name: string; enabled?: boolean; settings?: string }) {
    return request<{ guid: string }>('/admin/strategies', { method: 'POST', body: JSON.stringify(body) });
  },
  updateStrategy(guid: string, body: { name: string; enabled: boolean; settings: string }) {
    return request<unknown>(`/admin/strategies/${guid}`, { method: 'PUT', body: JSON.stringify(body) });
  },
  deleteStrategy(guid: string) {
    return request<unknown>(`/admin/strategies/${guid}`, { method: 'DELETE' });
  },
  assignStrategy(guid: string, body: { target_type: string; target_guid: string }) {
    return request<unknown>(`/admin/strategies/${guid}/assign`, { method: 'POST', body: JSON.stringify(body) });
  },
  unassignStrategy(guid: string, body: { target_type: string; target_guid: string }) {
    return request<unknown>(`/admin/strategies/${guid}/assign`, { method: 'DELETE', body: JSON.stringify(body) });
  },
  listStrategyAssignments(guid: string) {
    return request<{ users: string[]; devices: string[]; device_groups: string[] }>(`/admin/strategies/${guid}/assignments`);
  },
  strategyCatalog() {
    return request<{ options: Array<{ key: string; label: string; type: string }> }>('/admin/strategies/catalog');
  },

  // 控制角色
  listControlRoles() {
    return request<ControlRole[]>('/admin/control-roles');
  },
  createControlRole(body: { name: string; perms?: string; enabled?: boolean }) {
    return request<{ guid: string }>('/admin/control-roles', { method: 'POST', body: JSON.stringify(body) });
  },
  updateControlRole(guid: string, body: { name: string; perms: string; enabled?: boolean }) {
    return request<unknown>(`/admin/control-roles/${guid}`, { method: 'PUT', body: JSON.stringify(body) });
  },
  deleteControlRole(guid: string) {
    return request<unknown>(`/admin/control-roles/${guid}`, { method: 'DELETE' });
  },
  controlRoleCatalog() {
    return request<{ perms: Array<{ key: string; label: string }>; states: Array<{ key: string; label: string }> }>('/admin/control-roles/catalog');
  },
  getUserControlRole(userGuid: string) {
    return request<{ control_role_guid: string; control_role_name: string }>(`/admin/users/${userGuid}/control-role`);
  },
  assignUserControlRole(userGuid: string, control_role_guid: string) {
    return request<unknown>(`/admin/users/${userGuid}/control-role`, { method: 'POST', body: JSON.stringify({ control_role_guid }) });
  },

  // 通訊錄 tags / peers CRUD
  listTags(abGuid: string) {
    return request<{ tags: AbTag[] }>(`/ab/tags/${abGuid}`);
  },
  addTag(abGuid: string, body: { name: string; color?: string }) {
    return request<unknown>(`/ab/tag/add/${abGuid}`, { method: 'POST', body: JSON.stringify(body) });
  },
  updateTag(abGuid: string, body: { name: string; color?: string }) {
    return request<unknown>(`/ab/tag/update/${abGuid}`, { method: 'POST', body: JSON.stringify(body) });
  },
  deleteTag(abGuid: string, body: { name: string }) {
    return request<unknown>(`/ab/tag/${abGuid}`, { method: 'DELETE', body: JSON.stringify(body) });
  },
  listPeers(abGuid: string) {
    return request<{ peers: AbPeer[] }>(`/ab/peers/${abGuid}`);
  },
  addPeer(abGuid: string, body: AbPeer) {
    return request<unknown>(`/ab/peer/add/${abGuid}`, { method: 'POST', body: JSON.stringify(body) });
  },
  updatePeer(abGuid: string, body: AbPeer) {
    return request<unknown>(`/ab/peer/update/${abGuid}`, { method: 'POST', body: JSON.stringify(body) });
  },
  deletePeer(abGuid: string, body: { peer_id: string }) {
    return request<unknown>(`/ab/peer/${abGuid}`, { method: 'DELETE', body: JSON.stringify(body) });
  },
  listTrash(abGuid: string) {
    return request<{ peers: AbPeer[] }>(`/ab/${abGuid}/trash`);
  },
  restorePeer(abGuid: string, peer_id: string) {
    return request<unknown>(`/ab/${abGuid}/restore`, { method: 'POST', body: JSON.stringify({ peer_id }) });
  },
  purgePeer(abGuid: string, peerId: string) {
    return request<unknown>(`/ab/${abGuid}/trash/${encodeURIComponent(peerId)}`, { method: 'DELETE' });
  },

  // 部署預設
  getDeploymentPreset() {
    return request<DeploymentPreset>('/admin/settings/deployment-preset');
  },
  setDeploymentPreset(body: DeploymentPreset) {
    return request<DeploymentPreset>('/admin/settings/deployment-preset', { method: 'POST', body: JSON.stringify(body) });
  },

  // 通訊錄級密碼
  setAbPassword(guid: string, password: string) {
    return request<unknown>(`/admin/ab/${guid}/password`, { method: 'POST', body: JSON.stringify({ password }) });
  },

  // 設備群組存取權限
  listDeviceGroupAccess() {
    return request<DeviceGroupAccess[]>('/admin/groups/device-access');
  },
  addDeviceGroupAccess(body: { device_group_guid: string; target_type: string; target_guid: string }) {
    return request<unknown>('/admin/groups/device-access', { method: 'POST', body: JSON.stringify(body) });
  },
  removeDeviceGroupAccess(body: { device_group_guid: string; target_type: string; target_guid: string }) {
    return request<unknown>('/admin/groups/device-access', { method: 'DELETE', body: JSON.stringify(body) });
  },

  // 策略複製
  duplicateStrategy(guid: string, name?: string) {
    return request<{ guid: string }>(`/admin/strategies/${guid}/duplicate`, { method: 'POST', body: JSON.stringify({ name: name || '' }) });
  },

  // 自訂用戶端設定下載
  listClientBuilds() {
    return request<{ configured: boolean; builds: ClientBuild[]; retention_days: number; quota_bytes: number; usage_bytes: number }>('/admin/client-builds');
  },
  previewClientBuild(platform: ClientBuildPlatform, appName: string) {
    const params = new URLSearchParams({ platform });
    if (appName.trim()) params.set('app_name', appName.trim());
    return request<ClientBuildPreview>(`/admin/client-builds/preview?${params.toString()}`);
  },
  createClientBuild(platform: ClientBuildPlatform, appName = '') {
    return request<{ id: string }>('/admin/client-builds', {
      method: 'POST',
      body: JSON.stringify({ platform, ...(appName.trim() ? { app_name: appName.trim() } : {}) }),
    });
  },
  cancelClientBuild(id: string) {
    return request<{ id: string; status: string }>(`/admin/client-builds/${encodeURIComponent(id)}/cancel`, { method: 'POST', body: '{}' });
  },
  retryClientBuild(id: string) {
    return request<{ id: string }>(`/admin/client-builds/${encodeURIComponent(id)}/retry`, { method: 'POST', body: '{}' });
  },
  deleteClientBuild(id: string) {
    return request<unknown>(`/admin/client-builds/${encodeURIComponent(id)}`, { method: 'DELETE' });
  },
  async downloadClientBuild(id: string) {
    const token = getToken();
    const res = await fetch(`/api/admin/client-builds/${encodeURIComponent(id)}/download`, {
      headers: token ? { Authorization: `Bearer ${token}` } : {},
    });
    if (!res.ok) {
      const data = await res.json().catch(() => null);
      throw new Error(data?.error || `HTTP ${res.status}`);
    }
    // review2-B N-02：不再丟棄 X-Artifact-Verified 標頭，連同 blob 回傳，
    // 由 ClientBuilds.tsx 在未驗證時顯示警告／要求確認。
    return { blob: await res.blob(), verified: res.headers.get('x-artifact-verified') === 'true' };
  },
  listRecordings(limit = 50, offset = 0) {
    return request<{ recordings: Recording[]; total: number; enabled: boolean; recording_count: number; usage_bytes: number; quota_bytes: number }>(
      `/admin/recordings?limit=${limit}&offset=${offset}`,
    );
  },
  getRecordingSettings() {
    return request<RecordingSettings>('/admin/recordings/settings');
  },
  setRecordingSettings(body: { enabled: boolean; retention_days: number; max_file_bytes: number; quota_bytes: number }) {
    return request<RecordingSettings>('/admin/recordings/settings', {
      method: 'POST',
      body: JSON.stringify(body),
    });
  },
  recordingPlaybackUrl(id: string) {
    return request<{ url: string; expires_in: number }>(
      `/admin/recordings/${encodeURIComponent(id)}/playback-token`,
      { method: 'POST', body: '{}' },
    );
  },
  deleteRecording(id: string) {
    return request<{ id: string; deleted: boolean }>(`/admin/recordings/${encodeURIComponent(id)}`, {
      method: 'DELETE',
    });
  },
  async downloadClientConfig() {
    const token = getToken();
    const res = await fetch('/api/client-config', {
      headers: token ? { Authorization: `Bearer ${token}` } : {},
    });
    if (!res.ok) {
      const data = await res.json().catch(() => null);
      throw new Error(data?.error || `HTTP ${res.status}`);
    }
    return res.blob();
  },

  // 自訂用戶端部署封裝（config.json + 跨平台套用指令）
  async downloadClientBundle(body?: ClientBundleRequest) {
    const token = getToken();
    const res = await fetch('/api/admin/settings/client-bundle', {
      method: 'POST',
      headers: {
        'Content-Type': 'application/json',
        ...(token ? { Authorization: `Bearer ${token}` } : {}),
      },
      body: JSON.stringify(body ?? {}),
    });
    if (!res.ok) {
      const data = await res.json().catch(() => null);
      throw new Error(data?.error || (res.status === 502
        ? '服務暫時無法回應（HTTP 502）。請確認 API 服務已更新並查看伺服器日誌。'
        : `HTTP ${res.status}`));
    }
    return res.blob();
  },

  // Windows 一鍵安裝包（官方 MSI + 安裝後套用伺服器設定的啟動器）
  async downloadWindowsInstallerBundle(body?: ClientBundleRequest) {
    const token = getToken();
    const res = await fetch('/api/admin/settings/client-installer/windows', {
      method: 'POST',
      headers: {
        'Content-Type': 'application/json',
        ...(token ? { Authorization: `Bearer ${token}` } : {}),
      },
      body: JSON.stringify(body ?? {}),
    });
    if (!res.ok) {
      const data = await res.json().catch(() => null);
      throw new Error(data?.error || (res.status === 502
        ? '暫時無法取得官方 Windows 安裝程式，請稍後再試。'
        : `HTTP ${res.status}`));
    }
    return res.blob();
  },

  // 用戶端配置字串（剪貼簿匯入 / --config）與 hbbs 公鑰
  getClientConfig() {
    return request<ClientConfigPayload>('/admin/settings/client-config');
  },
  setHbbsKey(hbbs_key: string) {
    return request<{ hbbs_key: string }>('/admin/settings/hbbs-key', { method: 'POST', body: JSON.stringify({ hbbs_key }) });
  },

  getDeploymentMode(signal: AbortSignal) {
    return request<{ mode?: unknown } | null>('/admin/mode', { signal, cache: 'no-store' });
  },

  // 目前登入者的時區偏好
  getMyTimezone() {
    return request<{ timezone: string }>('/admin/me/timezone');
  },
  setMyTimezone(timezone: string) {
    return request<{ timezone: string }>('/admin/me/timezone', { method: 'POST', body: JSON.stringify({ timezone }) });
  },

  // 自訂品牌（白標）— 公開端點（無需登入）
  getBranding() {
    return request<BrandingPublic>('/branding');
  },
  getBrandingAdmin() {
    return request<BrandingAdmin>('/admin/settings/branding');
  },
  setBranding(body: BrandingSet) {
    return request<BrandingAdmin>('/admin/settings/branding', { method: 'POST', body: JSON.stringify(body) });
  },

  // SAML SSO 設定
  getSamlConfig() {
    return request<SamlConfig>('/admin/settings/saml');
  },
  setSamlConfig(body: SamlConfigSet) {
    return request<unknown>('/admin/settings/saml', { method: 'POST', body: JSON.stringify(body) });
  },
  testSaml() {
    return request<{ ok: boolean; entity_id: string; sso_url: string; has_cert: boolean }>('/admin/settings/saml/test', { method: 'POST', body: '{}' });
  },
  // SAML 預綁定（review2-A N2：僅管理員；未綁定管理員無法經 SAML 登入）
  listSamlBindings() {
    return request<SamlBinding[]>('/admin/settings/saml/bindings');
  },
  createSamlBinding(body: { user_guid: string; name_id: string; idp_entity_id?: string }) {
    return request<unknown>('/admin/settings/saml/bindings', { method: 'POST', body: JSON.stringify(body) });
  },
  deleteSamlBinding(identityHash: string) {
    return request<unknown>(`/admin/settings/saml/bindings/${encodeURIComponent(identityHash)}`, { method: 'DELETE' });
  },

  // 告警通知規則
  listAlarmRules() {
    return request<AlarmRule[]>('/admin/alarm-rules');
  },
  createAlarmRule(body: AlarmRuleSet) {
    return request<{ guid: string }>('/admin/alarm-rules', { method: 'POST', body: JSON.stringify(body) });
  },
  updateAlarmRule(guid: string, body: AlarmRuleSet) {
    return request<unknown>(`/admin/alarm-rules/${guid}`, { method: 'PUT', body: JSON.stringify(body) });
  },
  deleteAlarmRule(guid: string) {
    return request<unknown>(`/admin/alarm-rules/${guid}`, { method: 'DELETE' });
  },
  testAlarmRule(guid: string) {
    return request<{ sent_email: boolean; sent_webhook: boolean }>(`/admin/alarm-rules/${guid}/test`, { method: 'POST', body: '{}' });
  },

  // 設備連線歷史
  deviceHistory(guid: string, limit = 100, offset = 0) {
    return request<{ logs: DeviceHistoryEntry[] }>(`/devices/${guid}/history?limit=${limit}&offset=${offset}`);
  },

  // 設定備份 / 還原
  async exportSettings() {
    const token = getToken();
    const res = await fetch('/api/admin/settings/export', {
      headers: token ? { Authorization: `Bearer ${token}` } : {},
    });
    if (!res.ok) {
      const data = await res.json().catch(() => null);
      throw new Error(data?.error || `HTTP ${res.status}`);
    }
    return res.blob();
  },
  importSettings(body: unknown) {
    return request<{ imported: { settings: number; admin_roles: number; strategies: number; control_roles: number; alarm_rules: number } }>('/admin/settings/import', { method: 'POST', body: JSON.stringify(body) });
  },
};

export interface DashboardStats {
  users: number;
  devices: number;
  online_devices: number;
  address_books: number;
  audit_logs: number;
  recent_audits: Array<{ id: number; created_at: string; kind: string; action: string; detail: string | null }>;
}

export interface RoleScope {
  user_group_guids: string[];
  device_group_guids: string[];
  include_unassigned: boolean;
}

export interface AdminRole {
  guid: string;
  name: string;
  perms: string;
  role_type: 'global' | 'individual' | 'group_scoped';
  scope: RoleScope | null;
}

export interface PermCatalog {
  groups: Array<{ key: string; label: string; perms: Array<{ key: string; label: string }> }>;
}

export interface LoginPolicy {
  password_min_length: number;
  password_require_special: boolean;
  login_max_attempts: number;
}

export interface SmtpConfig {
  provider: string;
  smtp_host: string;
  smtp_port: number;
  smtp_user: string;
  smtp_from: string;
  zeabur_from: string;
  has_zeabur_key: boolean;
  smtp_oauth_tenant: string;
  smtp_oauth_client: string;
  has_smtp_oauth_secret: boolean;
  configured: boolean;
}
export interface SmtpConfigSet {
  provider: string;
  smtp_host: string;
  smtp_port: number;
  smtp_user: string;
  smtp_pass: string;
  smtp_from: string;
  zeabur_api_key: string;
  zeabur_from: string;
  smtp_oauth_tenant?: string;
  smtp_oauth_client?: string;
  smtp_oauth_secret?: string;
}

export interface EmailLog {
  id: number;
  email_id: string;
  provider: string;
  recipient: string;
  subject: string;
  status: string;
  created_at: string;
}

export interface EmailLogStatus {
  id: number;
  provider: string;
  email_id?: string;
  /** SMTP 的既有狀態，或 Zeabur 即時查詢後的正規化狀態。 */
  status?: string;
  /** Zeabur 回傳的信件明細；目前只需使用可供顯示的寄送狀態。 */
  detail?: { status?: string };
}

export interface RelayServer {
  host: string;
  port: number;
  note: string;
  region?: string;
}
export interface RelayConfig {
  servers: RelayServer[];
  hbbs_command: string;
  health: RelayHealth[];
}
export interface RelayHealth { address: string; online: boolean; latency_ms: number | null }
export interface Recording {
  id: string;
  uploader_name: string | null;
  device_guid: string | null;
  device_name: string | null;
  peer_id: string | null;
  // R2-N7：false 表示 peer_id 未對應到已登記設備（未驗證歸屬）。
  peer_verified: boolean;
  direction: string;
  // R3-N1：方向由上傳端自述，一律未驗證（目前無連線工作階段可比對）。
  direction_verified: boolean;
  original_name: string;
  format: 'mp4' | 'webm';
  size_bytes: number;
  sha256: string;
  created_at: string;
}
export interface RecordingSettings {
  enabled: boolean;
  retention_days: number;
  max_file_bytes: number;
  quota_bytes: number;
  recording_count: number;
  usage_bytes: number;
  storage_configured: boolean;
}
export type ClientBuildPlatform = 'windows-x64' | 'macos-arm64';
export interface ClientBuild {
  id: string;
  platform: ClientBuildPlatform | 'macos-x64';
  status: 'queued' | 'building' | 'ready' | 'failed' | 'cancelled' | 'expired';
  app_name: string;
  requested_by: number;
  attempts: number;
  progress_stage: string | null;
  progress_percent: number | null;
  created_at: string;
  finished_at: string | null;
  expires_at: string | null;
  sha256: string | null;
  size_bytes: number | null;
  download_count: number;
  failure: string | null;
  failure_detail: string | null;
  /** 伺服器端結構驗證是否通過（review2-B N-02）；升級前產物為 false。 */
  artifact_checked: boolean;
}
export interface ClientBuildPreview {
  configured: boolean;
  platform: ClientBuildPlatform;
  app_name: string;
  has_logo: boolean;
  logo_data: string;
  id_server: string;
  api_server: string;
  key_fingerprint: string;
  minimum_macos: string | null;
  retention_days: number;
  quota_bytes: number;
  usage_bytes: number;
  warnings: string[];
}
export interface RelayGeoipStatus {
  available: boolean;
  source: string; // maxmind | dbip | none
  db_age_days: number | null;
  db_path: string;
  has_maxmind_key: boolean;
}

// 用戶端配置字串（剪貼簿匯入 / --config）
export interface ClientConfigPayload {
  id_server: string;
  relay_host: string;
  api_server: string;
  hbbs_key: string;
  config_string: string;
  config_plain: string;
  config_json: Record<string, unknown>;
}

/** 自訂用戶端部署封裝的連線與顯示名稱。 */
export interface ClientBundleRequest {
  app_name: string;
  id_server: string;
  relay_server: string;
  api_server: string;
  hbbs_key: string;
}

export interface OidcConfig {
  oidc_enabled: boolean;
  oidc_issuer: string;
  oidc_client_id: string;
  oidc_scopes: string;
  oidc_display_name: string;
  has_secret: boolean;
}
export interface OidcConfigSet {
  oidc_enabled: boolean;
  oidc_issuer: string;
  oidc_client_id: string;
  oidc_client_secret: string;
  oidc_scopes: string;
  oidc_display_name: string;
}

export interface LdapConfig {
  ldap_enabled: boolean;
  ldap_url: string;
  ldap_bind_dn: string;
  ldap_user_base: string;
  ldap_user_filter: string;
  ldap_display_name_attr: string;
  has_password: boolean;
  ldap_starttls: boolean;
  ldap_search_scope: string;
}
export interface LdapConfigSet {
  ldap_enabled: boolean;
  ldap_url: string;
  ldap_bind_dn: string;
  ldap_bind_password: string;
  ldap_user_base: string;
  ldap_user_filter: string;
  ldap_display_name_attr: string;
  ldap_starttls: boolean;
  ldap_search_scope: string;
}

export interface Invite {
  id: number;
  /** 列表一律只回 token 前 8 字元；完整 token 只在建立當下回傳一次。 */
  token: string;
  /** token 前 8 字元（顯示用）。 */
  token_prefix: string;
  /** 保留相容欄位：一律 false（列表不再回完整 token）。 */
  token_full: boolean;
  name: string;
  email: string;
  is_admin: boolean;
  expires_at: string;
  used: boolean;
  mail_state: string;
}

export interface AbTag {
  name: string;
  color: string;
}

export interface Strategy {
  guid: string;
  name: string;
  enabled: boolean;
  settings: string;
}

export interface ControlRole {
  enabled: boolean;
  guid: string;
  name: string;
  perms: string;
}

export interface OtherSwitches {
  only_admin_can_view_logs: boolean;
  disable_accessible_devices: boolean;
  allow_share_ab_cross_group: boolean;
  require_deploy: boolean;
  // SSO 自動建帳號（JIT，review2-A N8）：預設 false，僅管理員可改。
  sso_jit_enabled?: boolean;
}

export interface SamlBinding {
  user_guid: string;
  user_name: string;
  identity_hash: string;
  created_at: string;
}

export interface ApiToken {
  guid: string;
  name: string;
  created_at: string;
  last_used_at: string | null;
  permissions: string;
  expires_at: string | null;
}

export interface DeploymentPreset {
  address_book_name: string;
  tag: string;
  alias: string;
  // R2-N8：密碼絕不以明文回傳。get 回 password: null + has_password；
  // set 時 password: null = 保留原值，非空字串 = 設定新密碼，
  // clear_password: true = 清除已設密碼。
  password: string | null;
  has_password: boolean;
  clear_password?: boolean;
  note: string;
}

export interface AbPeer {
  peer_id: string;
  alias: string;
  username: string;
  hostname: string;
  platform: string;
  tags: string[];
  password?: string;
  note?: string;
}

// 自訂品牌（白標）
export interface BrandingPublic {
  app_name: string;
  logo_url: string;
  primary_color: string;
  login_subtitle: string;
}
export interface BrandingAdmin {
  app_name: string;
  logo_data: string;
  primary_color: string;
  login_subtitle: string;
}
export interface BrandingSet {
  app_name: string;
  logo_data: string;
  keep_logo: boolean;
  primary_color: string;
  login_subtitle: string;
}

// SAML SSO
export interface SamlConfig {
  saml_enabled: boolean;
  saml_entity_id: string;
  saml_idp_metadata_url: string;
  saml_idp_sso_url: string;
  saml_acs_url: string;
  saml_display_name: string;
  has_cert: boolean;
  saml_idp_entity_id?: string;
}
export interface SamlConfigSet {
  saml_enabled: boolean;
  saml_entity_id: string;
  saml_idp_metadata_url: string;
  saml_idp_sso_url: string;
  saml_acs_url: string;
  saml_cert: string;
  saml_display_name: string;
  saml_idp_entity_id?: string;
}

// 告警通知規則
export interface AlarmRule {
  guid: string;
  enabled: boolean;
  name: string;
  kinds: string;
  min_severity: number | null;
  webhook_url: string | null;
  email_to: string | null;
  created_at: string;
}
export interface AlarmRuleSet {
  enabled: boolean;
  name: string;
  kinds: string;
  min_severity: number | null;
  webhook_url: string | null;
  email_to: string | null;
}

// 設備連線歷史
export interface DeviceHistoryEntry {
  id: number;
  created_at: string;
  kind: string;
  action: string;
  detail: string | null;
  note: string | null;
}

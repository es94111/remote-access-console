// 管理 API client。token 存 localStorage。

const TOKEN_KEY = 'rustdesk_admin_token';
const PERMS_KEY = 'rustdesk_admin_perms';
const IS_ADMIN_KEY = 'rustdesk_admin_is_admin';
const NAME_KEY = 'rustdesk_admin_name';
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
export function setSession(user: { is_admin: boolean; permissions: string[]; name?: string; display_name?: string }) {
  localStorage.setItem(IS_ADMIN_KEY, user.is_admin ? '1' : '0');
  localStorage.setItem(PERMS_KEY, JSON.stringify(user.permissions || []));
  localStorage.setItem(NAME_KEY, user.display_name || user.name || '');
}
export function clearSession() {
  localStorage.removeItem(TOKEN_KEY);
  localStorage.removeItem(PERMS_KEY);
  localStorage.removeItem(IS_ADMIN_KEY);
  localStorage.removeItem(NAME_KEY);
  notifySessionChanged();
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
    const msg = data?.error || `HTTP ${res.status}`;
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
  email_verified: boolean;
  group_id: number | null;
  group_name: string | null;
  role_id: number | null;
  token_version: number;
  ip_whitelist: string | null;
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
}

export interface GroupAccess {
  id: number;
  from_group_guid: string;
  from_group_name: string;
  to_group_guid: string;
  to_group_name: string;
}

export interface AuditLog {
  id: number;
  created_at: string;
  user_id: number | null;
  device_id: number | null;
  kind: string;
  action: string;
  detail: string | null;
}

export interface AdminLoginResp {
  access_token: string;
  user: { name: string; display_name: string; is_admin: boolean; permissions: string[] };
}

// ---------- 管理端點 ----------

export const api = {
  adminLogin(username: string, password: string) {
    return request<AdminLoginResp>('/admin/login', {
      method: 'POST',
      body: JSON.stringify({ username, password }),
    });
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
  assignUserGroup(guid: string, group_guid: string) {
    return request<unknown>(`/users/${guid}/group`, { method: 'POST', body: JSON.stringify({ group_guid }) });
  },
  forceLogout(guid: string) {
    return request<unknown>(`/users/${guid}/force-logout`, { method: 'POST', body: '{}' });
  },
  assignUserRole(guid: string, role_guid: string) {
    return request<unknown>(`/users/${guid}/role`, { method: 'POST', body: JSON.stringify({ role_guid }) });
  },
  setIpWhitelist(guid: string, whitelist: string) {
    return request<unknown>(`/users/${guid}/ip-whitelist`, { method: 'POST', body: JSON.stringify({ whitelist }) });
  },

  listDevices() {
    return request<{ devices: Device[] }>('/devices');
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

  listAudits(kind: 'conn' | 'file' | 'alarm' | 'console') {
    return request<{ logs: AuditLog[] }>(`/audits/${kind}`);
  },

  listAbProfiles() {
    return request<Array<{ guid: string; name: string; owner_user_id: number | null; is_shared: boolean }>>('/admin/ab/all');
  },

  // 儀表板
  dashboardStats() {
    return request<DashboardStats>('/admin/dashboard/stats');
  },

  // 管理角色
  listRoles() {
    return request<AdminRole[]>('/admin/roles');
  },
  createRole(body: { name: string; perms: string }) {
    return request<{ guid: string }>('/admin/roles', { method: 'POST', body: JSON.stringify(body) });
  },
  deleteRole(guid: string) {
    return request<unknown>(`/admin/roles/${guid}`, { method: 'DELETE' });
  },

  // 2FA 管理
  tfaStatus(guid: string) {
    return request<{ guid: string; enabled: boolean; email: string }>(`/admin/users/${guid}/tfa`);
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
  createDeviceGroup(body: { name: string; note?: string }) {
    return request<{ guid: string }>('/admin/groups/devices', { method: 'POST', body: JSON.stringify(body) });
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
  setSmtpConfig(body: { smtp_host: string; smtp_port: number; smtp_user: string; smtp_pass: string; smtp_from: string }) {
    return request<unknown>('/admin/settings/smtp', { method: 'POST', body: JSON.stringify(body) });
  },
  testSmtp(to?: string) {
    return request<{ sent: boolean; to: string }>('/admin/settings/smtp/test', { method: 'POST', body: JSON.stringify({ to: to || '' }) });
  },

  // 使用者邀請
  listInvites() {
    return request<Invite[]>('/admin/invites');
  },
  createInvite(body: { name: string; email?: string; is_admin?: boolean }) {
    return request<{ token: string; link: string; name: string; expires_at: string }>('/admin/invites', { method: 'POST', body: JSON.stringify(body) });
  },
  revokeInvite(token: string) {
    return request<unknown>(`/admin/invites/${token}`, { method: 'DELETE' });
  },

  // 2FA 備用碼
  generateBackupCodes(guid: string) {
    return request<{ codes: string[] }>(`/admin/users/${guid}/tfa/backup-codes`, { method: 'POST', body: '{}' });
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
};

export interface DashboardStats {
  users: number;
  devices: number;
  online_devices: number;
  address_books: number;
  audit_logs: number;
  recent_audits: Array<{ id: number; kind: string; action: string; detail: string | null }>;
}

export interface AdminRole {
  guid: string;
  name: string;
  perms: string;
}

export interface LoginPolicy {
  password_min_length: number;
  password_require_special: boolean;
  login_max_attempts: number;
}

export interface SmtpConfig {
  smtp_host: string;
  smtp_port: number;
  smtp_user: string;
  smtp_from: string;
  configured: boolean;
}

export interface Invite {
  token: string;
  name: string;
  email: string;
  is_admin: boolean;
  expires_at: string;
  used: boolean;
}

export interface AbTag {
  name: string;
  color: string;
}

export interface AbPeer {
  peer_id: string;
  alias: string;
  username: string;
  hostname: string;
  platform: string;
  tags: string[];
}

// 管理 API client。token 存 localStorage。

const TOKEN_KEY = 'rustdesk_admin_token';

export function getToken(): string | null {
  return localStorage.getItem(TOKEN_KEY);
}
export function setToken(t: string | null) {
  if (t) localStorage.setItem(TOKEN_KEY, t);
  else localStorage.removeItem(TOKEN_KEY);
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
    if (res.status === 401) setToken(null); // token 失效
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
  user: { name: string; display_name: string; is_admin: boolean };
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

  listDevices() {
    return request<{ devices: Device[] }>('/devices');
  },
  deleteDevice(guid: string) {
    return request<unknown>(`/devices/${guid}`, { method: 'DELETE' });
  },
  setDeviceStatus(guid: string, action: 'disable' | 'enable') {
    return request<unknown>(`/devices/${guid}/${action}`, { method: 'POST', body: '{}' });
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

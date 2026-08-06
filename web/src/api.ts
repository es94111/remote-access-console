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
    return request<Array<{ guid: string; name: string; owner_user_id: number | null; is_shared: boolean }>>('/ab/personal');
  },
};

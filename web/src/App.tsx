import { useSyncExternalStore } from 'react';
import { Link, Navigate, Route, Routes, useLocation } from 'react-router-dom';
import { clearSession, getIsAdmin, getPerms, getSessionSnapshot, subscribeSessionChanged } from './api';
import LoginPage from './pages/Login';
import RegisterPage from './pages/Register';
import DashboardPage from './pages/Dashboard';
import UsersPage from './pages/Users';
import DevicesPage from './pages/Devices';
import AuditsPage from './pages/Audits';
import AddressBooksPage from './pages/AddressBooks';
import RolesPage from './pages/Roles';
import GroupsPage from './pages/Groups';
import SettingsPage from './pages/Settings';
import InvitesPage from './pages/Invites';

function Layout() {
  const { pathname } = useLocation();
  const isAdmin = getIsAdmin();
  const perms = getPerms();
  const has = (p: string) => isAdmin || perms.includes(p);

  const navItems: Array<{ to: string; label: string; show: boolean }> = [
    { to: '/', label: '總覽', show: has('dashboard:view') },
    { to: '/users', label: '使用者', show: has('users:list') },
    { to: '/devices', label: '設備', show: has('devices:list') },
    { to: '/audits', label: '審計日誌', show: has('logs:view') },
    { to: '/addressbooks', label: '通訊錄', show: has('ab:list') },
    { to: '/groups', label: '群組', show: has('groups:list') },
    { to: '/roles', label: '管理角色', show: has('roles:list') },
    { to: '/invites', label: '邀請', show: has('users:invite') },
    { to: '/settings', label: '設定', show: has('settings:view') },
  ];

  return (
    <div className="layout">
      <nav className="sidebar">
        <h1>RustDesk 管理</h1>
        {navItems.filter((n) => n.show).map((n) => (
          <Link key={n.to} to={n.to} className={pathname === n.to ? 'active' : ''}>{n.label}</Link>
        ))}
        <button className="logout" onClick={() => { clearSession(); window.location.href = '/login'; }}>
          登出
        </button>
      </nav>
      <main className="content">
        <Routes>
          <Route path="/" element={<DashboardPage />} />
          <Route path="/users" element={<UsersPage />} />
          <Route path="/devices" element={<DevicesPage />} />
          <Route path="/audits" element={<AuditsPage />} />
          <Route path="/addressbooks" element={<AddressBooksPage />} />
          <Route path="/groups" element={<GroupsPage />} />
          <Route path="/roles" element={<RolesPage />} />
          <Route path="/invites" element={<InvitesPage />} />
          <Route path="/settings" element={<SettingsPage />} />
        </Routes>
      </main>
    </div>
  );
}

export default function App() {
  const token = useSyncExternalStore(subscribeSessionChanged, getSessionSnapshot, () => '');
  const authed = !!token;
  return (
    <Routes>
      <Route path="/login" element={authed ? <Navigate to="/" /> : <LoginPage />} />
      <Route path="/register" element={<RegisterPage />} />
      <Route path="/*" element={authed ? <Layout /> : <Navigate to="/login" />} />
    </Routes>
  );
}

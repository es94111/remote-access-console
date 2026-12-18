import { useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { Link, Navigate, Route, Routes, useLocation } from 'react-router-dom';
import {
  api, getIsAdmin, getPerms, getSessionSnapshot, getUserName, logoutAndRedirect, setTimezoneLocal, subscribeSessionChanged,
} from './api';
import { BrandingProvider, useBranding } from './context/BrandingContext';
import { DeploymentModeBadge, DeploymentModeNotice, DeploymentModeProvider } from './context/DeploymentModeContext';
import BrandMark from './components/BrandMark';
import LegalNotice from './components/LegalNotice';
import Icon, { type IconName } from './components/Icon';
import ThemeToggle from './components/ThemeToggle';
import LoginPage from './pages/Login';
import RegisterPage from './pages/Register';
import DashboardPage from './pages/Dashboard';
import UsersPage from './pages/Users';
import DevicesPage from './pages/Devices';
import AuditsPage from './pages/Audits';
import AddressBooksPage from './pages/AddressBooks';
import RolesPage from './pages/Roles';
import GroupsPage from './pages/Groups';
import StrategiesPage from './pages/Strategies';
import ControlRolesPage from './pages/ControlRoles';
import SettingsPage from './pages/Settings';
import InvitesPage from './pages/Invites';
import AlarmRulesPage from './pages/AlarmRules';
import ManagedSessionsPage from './pages/ManagedSessions';
import AccountSecurityPage from './pages/AccountSecurity';
import ClientBuildsPage from './pages/ClientBuilds';
import RecordingsPage from './pages/Recordings';

interface NavItem { to: string; label: string; icon: IconName; perm: string | string[] }

const NAV: NavItem[] = [
  { to: '/', label: '總覽', icon: 'gauge', perm: 'dashboard:view' },
  { to: '/users', label: '使用者', icon: 'users', perm: 'users:list' },
  { to: '/devices', label: '設備', icon: 'monitor', perm: 'devices:list' },
  { to: '/sessions', label: '活動連線', icon: 'monitor', perm: ['logs:view', 'devices:enroll'] },
  { to: '/audits', label: '審計日誌', icon: 'logs', perm: 'logs:view' },
  { to: '/recordings', label: '工作階段錄影', icon: 'monitor', perm: 'recordings:view' },
  { to: '/addressbooks', label: '通訊錄', icon: 'book', perm: 'ab:list' },
  { to: '/groups', label: '群組', icon: 'layers', perm: 'groups:list' },
  { to: '/roles', label: '管理角色', icon: 'shield', perm: 'roles:list' },
  { to: '/strategies', label: '策略', icon: 'layers', perm: 'strategies:list' },
  { to: '/control-roles', label: '控制角色', icon: 'shield', perm: 'control-roles:list' },
  { to: '/alarm-rules', label: '告警規則', icon: 'alert', perm: 'alerts:manage' },
  { to: '/invites', label: '邀請', icon: 'mail', perm: 'users:invite' },
  { to: '/account-security', label: '帳號安全', icon: 'shield', perm: '' },
  { to: '/client-builds', label: '用戶端產生器', icon: 'system', perm: 'client-builds:manage' },
  { to: '/settings', label: '設定', icon: 'settings', perm: 'settings:view' },
];

function Layout() {
  const { pathname } = useLocation();
  const [navOpen, setNavOpen] = useState(false);
  const mainRef = useRef<HTMLElement>(null);
  const isAdmin = getIsAdmin();
  const perms = getPerms();
  const userName = getUserName();
  const { branding } = useBranding();
  const brandName = branding.app_name.trim() || 'RustDesk Server';
  const items = NAV.filter(({ perm }) => isAdmin || [perm].flat().some((key) => !key || perms.includes(key)));
  const current = items.find((n) => n.to === pathname);

  // 換頁時關閉抽屜，並把焦點移到主要內容，讓讀屏使用者知道位置已改變
  useEffect(() => {
    setNavOpen(false);
    mainRef.current?.focus();
  }, [pathname]);

  // 掛載時同步伺服器端的時區偏好（讓既有 session 也套用帳號設定；失敗靜默忽略）
  useEffect(() => {
    api.getMyTimezone().then((resp) => setTimezoneLocal(resp.timezone)).catch(() => {});
  }, []);

  return (
    <div className="layout">
      <a className="skip-link" href="#main">跳至主要內容</a>

      {navOpen && (
        <button
          type="button"
          className="sidebar-scrim"
          aria-label="關閉導覽選單"
          onClick={() => setNavOpen(false)}
        />
      )}

      <nav className="sidebar" data-open={navOpen} aria-label="主要導覽">
        <div className="sidebar__brand">
          <span className="sidebar__brand-mark">
            {branding.logo_url ? (
              <img src={branding.logo_url} alt="" style={{ maxHeight: 24, maxWidth: 24, objectFit: 'contain' }} />
            ) : (
              <BrandMark size={24} />
            )}
          </span>
          <span className="sidebar__brand-text">
            <span className="sidebar__brand-title">{brandName}</span>
            <DeploymentModeBadge />
          </span>
        </div>

        <div className="sidebar__nav">
          {items.map((n) => (
            <Link
              key={n.to}
              to={n.to}
              className="sidebar__link"
              aria-current={pathname === n.to ? 'page' : undefined}
            >
              <Icon name={n.icon} />
              {n.label}
            </Link>
          ))}
        </div>

        <div className="sidebar__footer">
          {userName && (
            <p className="sidebar__user">
              登入身分：{userName}{isAdmin ? '（管理員）' : ''}
            </p>
          )}
          <ThemeToggle />
          <button
            type="button"
            className="sidebar__action"
            onClick={() => void logoutAndRedirect()}
          >
            <Icon name="logout" />
            登出
          </button>
          <LegalNotice className="sidebar__legal" />
        </div>
      </nav>

      <div className="main">
        <div className="topbar">
          <button
            type="button"
            className="btn btn--ghost btn--icon"
            aria-label="開啟導覽選單"
            aria-expanded={navOpen}
            onClick={() => setNavOpen(true)}
          >
            <Icon name="menu" />
          </button>
          <span className="topbar__title">{current?.label ?? brandName}</span>
          <span className="topbar__spacer" />
          <DeploymentModeBadge />
        </div>

        <main className="content" id="main" ref={mainRef} tabIndex={-1}>
          <DeploymentModeNotice />
          <Routes>
            <Route path="/" element={<DashboardPage />} />
            <Route path="/users" element={<UsersPage />} />
            <Route path="/devices" element={<DevicesPage />} />
            <Route path="/sessions" element={<ManagedSessionsPage />} />
            <Route path="/audits" element={<AuditsPage />} />
            <Route path="/recordings" element={<RecordingsPage />} />
            <Route path="/addressbooks" element={<AddressBooksPage />} />
            <Route path="/groups" element={<GroupsPage />} />
            <Route path="/roles" element={<RolesPage />} />
            <Route path="/strategies" element={<StrategiesPage />} />
            <Route path="/control-roles" element={<ControlRolesPage />} />
            <Route path="/alarm-rules" element={<AlarmRulesPage />} />
            <Route path="/invites" element={<InvitesPage />} />
            <Route path="/account-security" element={<AccountSecurityPage />} />
            <Route path="/client-builds" element={<ClientBuildsPage />} />
            <Route path="/settings" element={<SettingsPage />} />
          </Routes>
        </main>
      </div>
    </div>
  );
}

export default function App() {
  const token = useSyncExternalStore(subscribeSessionChanged, getSessionSnapshot, () => '');
  const authed = !!token;
  return (
    <BrandingProvider>
      <Routes>
        <Route path="/login" element={authed ? <Navigate to="/" /> : <LoginPage />} />
        <Route path="/register" element={<RegisterPage />} />
        <Route path="/*" element={authed ? <DeploymentModeProvider><Layout /></DeploymentModeProvider> : <Navigate to="/login" />} />
      </Routes>
    </BrandingProvider>
  );
}

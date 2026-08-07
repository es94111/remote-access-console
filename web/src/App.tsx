import { useState } from 'react';
import { Link, Navigate, Route, Routes, useLocation } from 'react-router-dom';
import { getToken, setToken } from './api';
import LoginPage from './pages/Login';
import DashboardPage from './pages/Dashboard';
import UsersPage from './pages/Users';
import DevicesPage from './pages/Devices';
import AuditsPage from './pages/Audits';
import AddressBooksPage from './pages/AddressBooks';
import RolesPage from './pages/Roles';
import GroupsPage from './pages/Groups';

function Layout() {
  const { pathname } = useLocation();
  return (
    <div className="layout">
      <nav className="sidebar">
        <h1>RustDesk 管理</h1>
        <Link to="/" className={pathname === '/' ? 'active' : ''}>總覽</Link>
        <Link to="/users" className={pathname.startsWith('/users') ? 'active' : ''}>使用者</Link>
        <Link to="/devices" className={pathname.startsWith('/devices') ? 'active' : ''}>設備</Link>
        <Link to="/audits" className={pathname.startsWith('/audits') ? 'active' : ''}>審計日誌</Link>
        <Link to="/addressbooks" className={pathname.startsWith('/addressbooks') ? 'active' : ''}>通訊錄</Link>
        <Link to="/groups" className={pathname.startsWith('/groups') ? 'active' : ''}>群組</Link>
        <Link to="/roles" className={pathname.startsWith('/roles') ? 'active' : ''}>管理角色</Link>
        <button className="logout" onClick={() => { setToken(null); window.location.href = '/login'; }}>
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
        </Routes>
      </main>
    </div>
  );
}

export default function App() {
  const [authed] = useState<boolean>(() => !!getToken());
  return (
    <Routes>
      <Route path="/login" element={authed ? <Navigate to="/" /> : <LoginPage />} />
      <Route path="/*" element={authed ? <Layout /> : <Navigate to="/login" />} />
    </Routes>
  );
}

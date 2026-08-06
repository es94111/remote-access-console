import { useState } from 'react';
import { Link, Navigate, Route, Routes, useLocation } from 'react-router-dom';
import { getToken, setToken } from './api';
import LoginPage from './pages/Login';
import UsersPage from './pages/Users';
import DevicesPage from './pages/Devices';
import AuditsPage from './pages/Audits';
import AddressBooksPage from './pages/AddressBooks';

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
        <button className="logout" onClick={() => { setToken(null); window.location.href = '/login'; }}>
          登出
        </button>
      </nav>
      <main className="content">
        <Routes>
          <Route path="/" element={<Overview />} />
          <Route path="/users" element={<UsersPage />} />
          <Route path="/devices" element={<DevicesPage />} />
          <Route path="/audits" element={<AuditsPage />} />
          <Route path="/addressbooks" element={<AddressBooksPage />} />
        </Routes>
      </main>
    </div>
  );
}

function Overview() {
  return (
    <div>
      <h2>系統總覽</h2>
      <p className="card">歡迎使用自架 RustDesk Server。左側選單可管理使用者、設備、審計日誌與通訊錄。</p>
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

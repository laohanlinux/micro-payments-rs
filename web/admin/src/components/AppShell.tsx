import { useState } from 'react';
import { NavLink, Outlet, useNavigate } from 'react-router-dom';
import { logout } from '../api';
import { canAdmin, canReview, useSession } from '../App';

function roleLabel(role: string): string {
  if (role === 'admin') return '管理员';
  if (role === 'reviewer') return '审核员';
  return role;
}

export default function AppShell() {
  const { user, setUser } = useSession();
  const navigate = useNavigate();
  const [pending, setPending] = useState(false);

  if (!user) return null;

  async function signOut() {
    setPending(true);
    try {
      await logout();
    } catch {
      // Clearing the local session still ends the browser session.
    } finally {
      setUser(null);
      setPending(false);
      navigate('/login', { replace: true });
    }
  }

  return (
    <div className="shell">
      <header className="topbar">
        <div className="brand">支付后台管理</div>
        <nav className="nav" aria-label="主导航">
          {canReview(user) && (
            <NavLink to="/reviews" className={({ isActive }) => (isActive ? 'active' : '')}>
              转账审核
            </NavLink>
          )}
          {canReview(user) && (
            <NavLink to="/transfers" className={({ isActive }) => (isActive ? 'active' : '')}>
              转账记录
            </NavLink>
          )}
          {canAdmin(user) && (
            <NavLink to="/users" className={({ isActive }) => (isActive ? 'active' : '')}>
              用户角色
            </NavLink>
          )}
          {canAdmin(user) && (
            <NavLink to="/audit" className={({ isActive }) => (isActive ? 'active' : '')}>
              审计日志
            </NavLink>
          )}
        </nav>
        <div className="account">
          <span className="email">{user.email}</span>
          <span className="roles">{user.roles.map(roleLabel).join(' / ') || '无角色'}</span>
          <button type="button" className="secondary" onClick={signOut} disabled={pending}>
            {pending ? '退出中…' : '退出登录'}
          </button>
        </div>
      </header>
      <main className="content">
        <Outlet />
      </main>
    </div>
  );
}

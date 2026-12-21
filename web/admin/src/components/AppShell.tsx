import { useEffect, useRef, useState } from 'react';
import { NavLink, Outlet, useLocation, useNavigate } from 'react-router-dom';
import { logout } from '../api';
import { canAdmin, canReview, useSession } from '../App';
import BrandMark from './BrandMark';
import EditorialAvatar from './EditorialAvatar';
import SidebarIcon, { type SidebarIconName } from './SidebarIcon';

function roleLabel(role: string): string {
  if (role === 'admin') return '管理员';
  if (role === 'reviewer') return '审核员';
  return role;
}

function shortId(value: string): string {
  if (value.length <= 12) return value;
  return `${value.slice(0, 6)}…${value.slice(-4)}`;
}

function todayLabel(): string {
  return new Intl.DateTimeFormat('zh-CN', {
    year: 'numeric',
    month: '2-digit',
    day: '2-digit',
  }).format(new Date());
}

function currentViewLabel(pathname: string): string {
  if (pathname.startsWith('/reviews')) return '转账审核';
  if (pathname.startsWith('/transfers')) return '转账记录';
  if (pathname.startsWith('/users')) return '用户角色';
  if (pathname.startsWith('/audit')) return '审计日志';
  return '控制台';
}

interface NavItem {
  to: string;
  label: string;
  icon: SidebarIconName;
  index: string;
}

const RISK_NAV: NavItem[] = [
  { to: '/reviews', label: '转账审核', icon: 'review', index: '01' },
  { to: '/transfers', label: '转账记录', icon: 'transfers', index: '02' },
];

const ADMIN_NAV: NavItem[] = [
  { to: '/users', label: '用户角色', icon: 'users', index: '03' },
  { to: '/audit', label: '审计日志', icon: 'audit', index: '04' },
];

function NavRow({ item }: { item: NavItem }) {
  return (
    <NavLink
      to={item.to}
      aria-label={item.label}
      title={item.label}
      className={({ isActive }) => (isActive ? 'nav-link active' : 'nav-link')}
    >
      <SidebarIcon name={item.icon} className="nav-icon" />
      <span className="nav-label">{item.label}</span>
      <span className="nav-index" aria-hidden="true">
        {item.index}
      </span>
    </NavLink>
  );
}

export default function AppShell() {
  const { user, setUser } = useSession();
  const navigate = useNavigate();
  const location = useLocation();
  const [pending, setPending] = useState(false);
  const [collapsed, setCollapsed] = useState(false);
  const [navQuery, setNavQuery] = useState('');
  const searchRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    function onKeyDown(event: KeyboardEvent) {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'k') {
        event.preventDefault();
        setCollapsed(false);
        window.setTimeout(() => searchRef.current?.focus(), 0);
      }
    }
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  if (!user) return null;

  const roleLabels = user.roles.map(roleLabel).join(' / ') || '无角色';
  const normalizedQuery = navQuery.trim().toLowerCase();
  const filterItems = (items: NavItem[]) =>
    normalizedQuery
      ? items.filter((item) => item.label.toLowerCase().includes(normalizedQuery))
      : items;
  const riskItems = canReview(user) ? filterItems(RISK_NAV) : [];
  const adminItems = canAdmin(user) ? filterItems(ADMIN_NAV) : [];
  const currentView = currentViewLabel(location.pathname);
  const today = todayLabel();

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
    <div className={collapsed ? 'shell sidebar-is-collapsed' : 'shell'}>
      <aside className={collapsed ? 'sidebar is-collapsed' : 'sidebar'} aria-label="后台导航">
        <header className="sidebar-head">
          <div className="brand-lockup">
            <BrandMark />
            <span className="brand-wordmark">Micro Pay</span>
            <span className="brand-chip">OPS</span>
          </div>
          <button
            type="button"
            className="icon-button collapse-button"
            onClick={() => setCollapsed((current) => !current)}
            aria-label={collapsed ? '展开侧边栏' : '折叠侧边栏'}
            aria-expanded={!collapsed}
            title={collapsed ? '展开侧边栏' : '折叠侧边栏'}
          >
            <SidebarIcon name={collapsed ? 'expand' : 'collapse'} />
          </button>
        </header>

        <label className="sidebar-search">
          <SidebarIcon name="search" className="search-icon" />
          <input
            ref={searchRef}
            type="search"
            aria-label="搜索导航"
            placeholder="搜索页面…"
            value={navQuery}
            onChange={(event) => setNavQuery(event.target.value)}
          />
          <span className="command-shortcut" aria-hidden="true">
            ⌘K
          </span>
        </label>

        <nav className="sidebar-nav" aria-label="主导航">
          {riskItems.length > 0 && (
            <div className="nav-group">
              <p className="eyebrow">Risk operations</p>
              <div className="nav-list">
                {riskItems.map((item) => (
                  <NavRow key={item.to} item={item} />
                ))}
              </div>
            </div>
          )}
          {adminItems.length > 0 && (
            <div className="nav-group">
              <p className="eyebrow">Access &amp; audit</p>
              <div className="nav-list">
                {adminItems.map((item) => (
                  <NavRow key={item.to} item={item} />
                ))}
              </div>
            </div>
          )}
          {riskItems.length === 0 && adminItems.length === 0 && (
            <p className="nav-empty">没有匹配页面</p>
          )}
        </nav>

        <div className="sidebar-spacer" />

        <section className="sidebar-card session-card" aria-label="会话状态">
          <div className="sidebar-card-head">
            <h2 className="card-title">会话状态</h2>
            <span className="status-pill">
              <span className="status-dot" aria-hidden="true" />
              在线
            </span>
          </div>
          <p className="role-line">{roleLabels}</p>
          <p className="mono-meta">UID {shortId(user.id)}</p>
        </section>

        <section className="sidebar-card utility-card" aria-label="当前视图">
          <p className="eyebrow">Workspace</p>
          <div className="utility-row">
            <span>当前视图</span>
            <span className="mono">{currentView}</span>
          </div>
          <div className="utility-row">
            <span>日期</span>
            <span className="mono">{today}</span>
          </div>
        </section>

        <footer className="user-row">
          <EditorialAvatar seed={user.id} />
          <div className="user-copy">
            <span className="user-email">{user.email}</span>
            <span className="user-role">{roleLabels}</span>
          </div>
          <button
            type="button"
            className="signout-button"
            onClick={signOut}
            disabled={pending}
            aria-label={pending ? '退出中…' : '退出登录'}
            title={pending ? '退出中…' : '退出登录'}
          >
            <SidebarIcon name="logout" />
          </button>
        </footer>
      </aside>

      <div className="workspace">
        <main className="content">
          <Outlet />
        </main>
      </div>
    </div>
  );
}

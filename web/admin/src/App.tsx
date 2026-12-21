import { createContext, useContext, useEffect, useMemo, useState, type ReactNode } from 'react';
import { BrowserRouter, Navigate, Outlet, Route, Routes } from 'react-router-dom';
import { getSession, setSessionListener } from './api';
import AppShell from './components/AppShell';
import Audit from './pages/Audit';
import Login from './pages/Login';
import Reviews from './pages/Reviews';
import Transfers from './pages/Transfers';
import Users from './pages/Users';
import type { User } from './types';

interface SessionValue {
  user: User | null;
  setUser: (user: User | null) => void;
}

const SessionContext = createContext<SessionValue | null>(null);

export function useSession(): SessionValue {
  const value = useContext(SessionContext);
  if (!value) {
    throw new Error('useSession must be used inside AppRoutes');
  }
  return value;
}

export function canReview(user: User | null): boolean {
  return user?.roles.includes('reviewer') ?? false;
}

export function canAdmin(user: User | null): boolean {
  return user?.roles.includes('admin') ?? false;
}

function RequireSession() {
  const { user, setUser } = useSession();
  const [state, setState] = useState<'loading' | 'ready' | 'anonymous'>(
    user ? 'ready' : 'loading',
  );

  useEffect(() => {
    if (user) {
      setState('ready');
      return;
    }
    setState('loading');
    let active = true;
    getSession()
      .then((response) => {
        if (!active) return;
        setUser(response.user);
        setState('ready');
      })
      .catch(() => {
        if (active) setState('anonymous');
      });
    return () => {
      active = false;
    };
  }, [user, setUser]);

  if (state === 'anonymous') {
    return <Navigate to="/login" replace />;
  }
  if (state === 'loading' || !user) {
    return <div className="page-status">正在加载会话…</div>;
  }
  return <Outlet />;
}

function RequireRole({ role, children }: { role: 'admin' | 'reviewer'; children: ReactNode }) {
  const { user } = useSession();
  const allowed = role === 'admin' ? canAdmin(user) : canReview(user);
  if (!allowed) {
    return (
      <section className="panel permission-panel">
        <p role="alert">当前账号没有访问此页面的权限。</p>
      </section>
    );
  }
  return <>{children}</>;
}

function HomeRedirect() {
  const { user } = useSession();
  if (canReview(user)) return <Navigate to="/reviews" replace />;
  if (canAdmin(user)) return <Navigate to="/users" replace />;
  return <p role="alert">当前账号没有后台权限。</p>;
}

export function AppRoutes() {
  const [user, setUser] = useState<User | null>(null);
  const value = useMemo(() => ({ user, setUser }), [user]);
  useEffect(() => {
    setSessionListener(setUser);
    return () => setSessionListener(null);
  }, []);
  return (
    <SessionContext.Provider value={value}>
      <Routes>
        <Route path="/login" element={<Login />} />
        <Route element={<RequireSession />}>
          <Route element={<AppShell />}>
            <Route path="/" element={<HomeRedirect />} />
            <Route
              path="/reviews"
              element={
                <RequireRole role="reviewer">
                  <Reviews />
                </RequireRole>
              }
            />
            <Route
              path="/transfers"
              element={
                <RequireRole role="reviewer">
                  <Transfers />
                </RequireRole>
              }
            />
            <Route
              path="/users"
              element={
                <RequireRole role="admin">
                  <Users />
                </RequireRole>
              }
            />
            <Route
              path="/audit"
              element={
                <RequireRole role="admin">
                  <Audit />
                </RequireRole>
              }
            />
          </Route>
        </Route>
        <Route path="*" element={<Navigate to="/" replace />} />
      </Routes>
    </SessionContext.Provider>
  );
}

export default function App() {
  return (
    <BrowserRouter>
      <AppRoutes />
    </BrowserRouter>
  );
}

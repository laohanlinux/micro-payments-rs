import { useState, type FormEvent } from 'react';
import { useNavigate } from 'react-router-dom';
import { login } from '../api';
import { canAdmin, canReview, useSession } from '../App';
import BrandMark from '../components/BrandMark';
import type { User } from '../types';

function landingPath(user: User): string {
  if (canReview(user)) return '/reviews';
  if (canAdmin(user)) return '/users';
  return '/';
}

export default function Login() {
  const { setUser } = useSession();
  const navigate = useNavigate();
  const [email, setEmail] = useState('');
  const [password, setPassword] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState(false);

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    setError(null);
    setPending(true);
    try {
      const response = await login(email, password);
      setUser(response.user);
      navigate(landingPath(response.user), { replace: true });
    } catch (caught) {
      setError(caught instanceof Error ? caught.message : '登录失败');
    } finally {
      setPending(false);
    }
  }

  return (
    <main className="login-page">
      <section className="login-panel" aria-label="后台登录">
        <header className="login-header">
          <div className="brand-lockup">
            <BrandMark />
            <span className="brand-wordmark">Micro Pay</span>
            <span className="brand-chip">OPS</span>
          </div>
          <span className="eyebrow">Internal</span>
        </header>

        <div className="login-copy">
          <p className="eyebrow">Operations console</p>
          <h1>支付后台管理</h1>
          <p className="hint">仅限内部运营和风控人员登录</p>
        </div>

        <form className="login-card" onSubmit={submit}>
          <label htmlFor="email">邮箱</label>
          <input
            id="email"
            type="email"
            autoComplete="username"
            value={email}
            onChange={(event) => setEmail(event.target.value)}
            required
          />
          <label htmlFor="password">密码</label>
          <input
            id="password"
            type="password"
            autoComplete="current-password"
            value={password}
            onChange={(event) => setPassword(event.target.value)}
            required
          />
          {error && (
            <p role="alert" className="error">
              {error}
            </p>
          )}
          <button type="submit" disabled={pending}>
            {pending ? '登录中…' : '登录'}
          </button>
        </form>

        <p className="login-footnote">会话受服务端保护 · 页面可见性由账号角色决定</p>
      </section>
    </main>
  );
}

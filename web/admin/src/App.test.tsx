import { describe, expect, it, vi } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter } from 'react-router-dom';
import { AppRoutes } from './App';

function reply(status: number, body: unknown) {
  return {
    ok: status >= 200 && status < 300,
    status,
    headers: new Headers({ 'content-type': 'application/json' }),
    json: async () => body,
    text: async () => JSON.stringify(body),
  } as unknown as Response;
}

describe('admin app shell', () => {
  it('shows login errors', async () => {
    const fetchMock = vi.fn().mockResolvedValue(
      reply(401, {
        error: { code: 'unauthenticated', message: 'unauthenticated: invalid email or password' },
      }),
    );
    vi.stubGlobal('fetch', fetchMock);

    const user = userEvent.setup();
    render(
      <MemoryRouter initialEntries={['/login']}>
        <AppRoutes />
      </MemoryRouter>,
    );

    await user.type(screen.getByLabelText('邮箱'), 'admin@example.com');
    await user.type(screen.getByLabelText('密码'), 'wrong');
    await user.click(screen.getByRole('button', { name: '登录' }));

    expect(await screen.findByRole('alert')).toHaveTextContent(
      'unauthenticated: invalid email or password',
    );
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });

  it('logs in and shows nav for the user roles', async () => {
    const fetchMock = vi.fn(async (url: string) => {
      if (url.startsWith('/api/users')) {
        return reply(200, { users: [], next_cursor: '' });
      }
      return reply(200, {
        user: { id: 'u1', email: 'admin@example.com', roles: ['admin'] },
      });
    });
    vi.stubGlobal('fetch', fetchMock);

    const user = userEvent.setup();
    render(
      <MemoryRouter initialEntries={['/login']}>
        <AppRoutes />
      </MemoryRouter>,
    );

    await user.type(screen.getByLabelText('邮箱'), 'admin@example.com');
    await user.type(screen.getByLabelText('密码'), 'correct horse battery staple');
    await user.click(screen.getByRole('button', { name: '登录' }));

    expect(await screen.findByText('admin@example.com')).toBeInTheDocument();
    expect(screen.getByRole('link', { name: '用户角色' })).toBeInTheDocument();
    expect(screen.getByRole('link', { name: '审计日志' })).toBeInTheDocument();
    expect(screen.queryByRole('link', { name: '转账审核' })).not.toBeInTheDocument();
    expect(screen.queryByRole('link', { name: '转账记录' })).not.toBeInTheDocument();
    expect(await screen.findByRole('heading', { name: '用户角色管理' })).toBeInTheDocument();
  });

  it('loads an existing session and builds nav from its roles', async () => {
    const fetchMock = vi.fn(async (url: string) => {
      if (url.startsWith('/api/reviews')) {
        return reply(200, { transfers: [], next_cursor: '' });
      }
      return reply(200, {
        user: { id: 'u2', email: 'reviewer@example.com', roles: ['reviewer'] },
      });
    });
    vi.stubGlobal('fetch', fetchMock);

    render(
      <MemoryRouter initialEntries={['/reviews']}>
        <AppRoutes />
      </MemoryRouter>,
    );

    expect(await screen.findByText('reviewer@example.com')).toBeInTheDocument();
    expect(screen.getByRole('link', { name: '转账审核' })).toBeInTheDocument();
    expect(screen.getByRole('link', { name: '转账记录' })).toBeInTheDocument();
    expect(screen.queryByRole('link', { name: '用户角色' })).not.toBeInTheDocument();
    expect(screen.queryByRole('link', { name: '审计日志' })).not.toBeInTheDocument();
    expect(fetchMock).toHaveBeenCalledWith(
      '/api/session',
      expect.objectContaining({ credentials: 'same-origin' }),
    );
  });

  it('filters sidebar navigation and collapses into an icon rail', async () => {
    const fetchMock = vi.fn(async (url: string) => {
      if (url.startsWith('/api/reviews')) {
        return reply(200, { transfers: [], next_cursor: '' });
      }
      return reply(200, {
        user: {
          id: 'u3',
          email: 'ops@example.com',
          roles: ['admin', 'reviewer'],
        },
      });
    });
    vi.stubGlobal('fetch', fetchMock);

    const user = userEvent.setup();
    render(
      <MemoryRouter initialEntries={['/reviews']}>
        <AppRoutes />
      </MemoryRouter>,
    );

    await screen.findByText('ops@example.com');
    expect(screen.getByRole('link', { name: '转账审核' })).toHaveAttribute(
      'aria-current',
      'page',
    );
    expect(screen.getByRole('link', { name: '审计日志' })).toBeInTheDocument();

    const search = screen.getByLabelText('搜索导航');
    await user.type(search, '审计');
    expect(screen.getByRole('link', { name: '审计日志' })).toBeInTheDocument();
    expect(screen.queryByRole('link', { name: '转账审核' })).not.toBeInTheDocument();

    await user.clear(search);
    await user.click(screen.getByRole('button', { name: '折叠侧边栏' }));
    expect(screen.getByRole('button', { name: '展开侧边栏' })).toHaveAttribute(
      'aria-expanded',
      'false',
    );
    expect(screen.getByRole('link', { name: '用户角色' })).toBeInTheDocument();
  });
});


describe('revoked access in the admin shell', () => {
  it('refreshes the session on 403 and replaces the page with no-permission', async () => {
    document.cookie = 'admin_csrf=test-csrf; path=/';
    const fetchMock = vi.fn(async (url: string, init?: RequestInit) => {
      if (url === '/api/session' && (init?.method ?? 'GET') === 'GET') {
        return reply(200, {
          user: {
            id: 'u1',
            email: 'admin@example.com',
            roles: ['admin', 'reviewer'],
          },
        });
      }
      if (url.startsWith('/api/users')) {
        return reply(403, { error: { code: 'forbidden', message: 'only an admin may do this' } });
      }
      if (url === '/api/session/refresh') {
        return reply(200, {
          user: { id: 'u1', email: 'admin@example.com', roles: ['reviewer'] },
        });
      }
      throw new Error(`unexpected ${url} ${init?.method ?? 'GET'}`);
    });
    vi.stubGlobal('fetch', fetchMock);

    render(
      <MemoryRouter initialEntries={['/users']}>
        <AppRoutes />
      </MemoryRouter>,
    );

    expect(
      await screen.findByText('当前账号没有访问此页面的权限。'),
    ).toBeInTheDocument();
    await waitFor(() =>
      expect(screen.queryByRole('link', { name: '用户角色' })).not.toBeInTheDocument(),
    );
    expect(screen.getByRole('link', { name: '转账审核' })).toBeInTheDocument();
  });
});

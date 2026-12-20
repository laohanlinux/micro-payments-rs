import { describe, expect, it, vi } from 'vitest';
import {
  ApiError,
  approveTransfer,
  getReviewDetail,
  listAudit,
  listReviews,
  listTransfers,
  listUsers,
  refreshSession,
  setSessionListener,
  setUserRoles,
} from './api';

function reply(status: number, body: unknown) {
  return {
    ok: status >= 200 && status < 300,
    status,
    headers: new Headers({ 'content-type': 'application/json' }),
    json: async () => body,
    text: async () => JSON.stringify(body),
  } as unknown as Response;
}

function csrf(token = 'csrf-123') {
  document.cookie = `admin_csrf=${token}; path=/`;
}

describe('admin api client', () => {
  it('sends credentials, JSON body, and the CSRF header on mutations', async () => {
    csrf();
    const fetchMock = vi.fn().mockResolvedValue(
      reply(200, {
        user: { id: 'u1', email: 'alice@example.com', roles: ['reviewer'], created_at: '2023-11-14T22:13:20Z' },
      }),
    );
    vi.stubGlobal('fetch', fetchMock);

    await setUserRoles('u1', ['reviewer']);

    expect(fetchMock).toHaveBeenCalledTimes(1);
    const [url, init] = fetchMock.mock.calls[0] as [string, RequestInit];
    expect(url).toBe('/api/users/u1/roles');
    expect(init.method).toBe('PUT');
    expect(init.credentials).toBe('same-origin');
    expect(init.body).toBe(JSON.stringify({ roles: ['reviewer'] }));
    const headers = init.headers as Record<string, string>;
    expect(headers['Content-Type']).toBe('application/json');
    expect(headers['X-CSRF-Token']).toBe('csrf-123');
  });

  it('refreshes once on 401 and retries the request', async () => {
    csrf();
    let usersCalls = 0;
    const fetchMock = vi.fn(async (url: string, init?: RequestInit) => {
      if (url === '/api/users') {
        usersCalls += 1;
        if (usersCalls === 1) {
          return reply(401, { error: { code: 'unauthenticated', message: 'token expired' } });
        }
        return reply(200, { users: [{ id: 'u1', email: 'alice@example.com', roles: [], created_at: '2023-11-14T22:13:20Z' }], next_cursor: '' });
      }
      if (url === '/api/session/refresh') {
        expect((init?.headers as Record<string, string>)['X-CSRF-Token']).toBe('csrf-123');
        expect(init?.method).toBe('POST');
        return reply(200, { user: { id: 'u1', email: 'alice@example.com', roles: ['admin'] } });
      }
      throw new Error(`unexpected ${url}`);
    });
    vi.stubGlobal('fetch', fetchMock);

    const result = await listUsers();
    expect(result.users).toHaveLength(1);
    expect(fetchMock).toHaveBeenCalledTimes(3);
    expect(fetchMock.mock.calls.filter(([url]) => url === '/api/session/refresh')).toHaveLength(1);
  });

  it('single-flights refresh across concurrent requests', async () => {
    csrf();
    const seen: Record<string, number> = {};
    let refreshCalls = 0;
    const fetchMock = vi.fn(async (url: string) => {
      if (url === '/api/session/refresh') {
        refreshCalls += 1;
        await Promise.resolve();
        return reply(200, { user: { id: 'u1', email: 'alice@example.com', roles: ['reviewer'] } });
      }
      const key = url;
      seen[key] = (seen[key] ?? 0) + 1;
      if (seen[key] === 1) {
        return reply(401, { error: { code: 'unauthenticated', message: 'expired' } });
      }
      if (url === '/api/reviews?cursor=') {
        return reply(200, { transfers: [], next_cursor: '' });
      }
      return reply(200, { users: [], next_cursor: '' });
    });
    vi.stubGlobal('fetch', fetchMock);

    const results = await Promise.allSettled([listReviews(''), listUsers()]);
    expect(results[0].status).toBe('fulfilled');
    expect(results[1].status).toBe('fulfilled');
    expect(refreshCalls).toBe(1);
  });

  it('surfaces the shared error shape', async () => {
    csrf();
    vi.stubGlobal(
      'fetch',
      vi.fn().mockResolvedValue(
        reply(422, {
          error: {
            code: 'invalid_input',
            message: 'invalid input: roles',
            request_id: 'req-1',
            fields: { roles: 'unknown role bad' },
          },
        }),
      ),
    );

    const error = await setUserRoles('u1', ['bad']).catch((caught: unknown) => caught);
    expect(error).toBeInstanceOf(ApiError);
    const apiError = error as ApiError;
    expect(apiError.status).toBe(422);
    expect(apiError.code).toBe('invalid_input');
    expect(apiError.fields).toEqual({ roles: 'unknown role bad' });
    expect(apiError.requestId).toBe('req-1');
  });

  it('forwards review actions with the note', async () => {
    csrf();
    const fetchMock = vi.fn().mockResolvedValue(
      reply(200, {
        transfer: {
          id: 't1',
          from_wallet_id: 'w1',
          to_wallet_id: 'w2',
          amount: 1500,
          currency: 'USD',
          state: 'funds_held',
          failure_reason: '',
          created_at: '2023-11-14T22:13:20Z',
          updated_at: '2023-11-14T22:15:00Z',
        },
      }),
    );
    vi.stubGlobal('fetch', fetchMock);

    await approveTransfer('t1', 'called Alice');
    const [url, init] = fetchMock.mock.calls[0] as [string, RequestInit];
    expect(url).toBe('/api/reviews/t1/approve');
    expect(init.body).toBe(JSON.stringify({ note: 'called Alice' }));
    expect((init.headers as Record<string, string>)['X-CSRF-Token']).toBe('csrf-123');
  });

  it('requests review detail and audit pages with query parameters', async () => {
    csrf();
    const fetchMock = vi.fn(async (url: string) =>
      reply(200, url.startsWith('/api/audit') ? { entries: [], next_cursor: '' } : { id: 't1' }),
    );
    vi.stubGlobal('fetch', fetchMock);

    await getReviewDetail('t/1');
    expect(fetchMock.mock.calls[0][0]).toBe('/api/reviews/t%2F1');

    await listAudit('transfer', {
      query: 'called Alice',
      cursor: 'next',
      limit: 25,
      action: 'transfer.approve',
      from: '2023-11-14T00:00:00Z',
      to: '2023-11-15T00:00:00Z',
    });
    expect(fetchMock.mock.calls[1][0]).toBe(
      '/api/audit?source=transfer&query=called+Alice&action=transfer.approve&from=2023-11-14T00%3A00%3A00Z&to=2023-11-15T00%3A00%3A00Z&cursor=next&limit=25',
    );

    await listAudit('auth');
    expect(fetchMock.mock.calls[2][0]).toBe('/api/audit?source=auth');
  });

  it('requests filtered transfer history', async () => {
    const fetchMock = vi
      .fn()
      .mockResolvedValue(reply(200, { transfers: [], next_cursor: '' }));
    vi.stubGlobal('fetch', fetchMock);

    await listTransfers({ state: 'failed', userId: 'u1', cursor: 'abc', limit: 10 });
    expect(fetchMock.mock.calls[0][0]).toBe(
      '/api/transfers?state=failed&user_id=u1&cursor=abc&limit=10',
    );

    await listTransfers();
    expect(fetchMock.mock.calls[1][0]).toBe('/api/transfers');
  });

  it('requests users with role filters', async () => {
    const fetchMock = vi.fn().mockResolvedValue(reply(200, { users: [], next_cursor: '' }));
    vi.stubGlobal('fetch', fetchMock);

    await listUsers({ query: 'bob', role: 'reviewer', cursor: 'next', limit: 5 });
    expect(fetchMock.mock.calls[0][0]).toBe(
      '/api/users?query=bob&cursor=next&role=reviewer&limit=5',
    );
  });
});


describe('session refresh coordination', () => {
  it('refreshes the session and notifies the app when an API call returns 403', async () => {
    csrf();
    const listener = vi.fn();
    setSessionListener(listener);
    const fetchMock = vi.fn(async (url: string) => {
      if (url === '/api/users/u1/roles') {
        return reply(403, { error: { code: 'forbidden', message: 'only an admin may do this' } });
      }
      if (url === '/api/session/refresh') {
        return reply(200, { user: { id: 'u1', email: 'alice@example.com', roles: ['reviewer'] } });
      }
      throw new Error(`unexpected ${url}`);
    });
    vi.stubGlobal('fetch', fetchMock);

    const error = await setUserRoles('u1', ['reviewer']).catch((caught: unknown) => caught);
    expect(error).toBeInstanceOf(ApiError);
    expect((error as ApiError).status).toBe(403);
    expect(listener).toHaveBeenCalledWith({
      id: 'u1',
      email: 'alice@example.com',
      roles: ['reviewer'],
    });
    expect(fetchMock.mock.calls.filter(([url]) => url === '/api/session/refresh')).toHaveLength(1);
    setSessionListener(null);
  });

  it('serializes refresh across tabs with Web Locks', async () => {
    csrf();
    let tail: Promise<void> = Promise.resolve();
    const lockNames: string[] = [];
    const request = vi.fn((name: string, callback: () => Promise<unknown>) => {
      lockNames.push(name);
      const run = tail.then(callback);
      tail = run.then(
        () => undefined,
        () => undefined,
      );
      return run;
    });
    Object.defineProperty(navigator, 'locks', {
      value: { request },
      configurable: true,
    });
    let active = 0;
    let maxActive = 0;
    let refreshCalls = 0;
    const fetchMock = vi.fn(async (url: string) => {
      if (url !== '/api/session/refresh') throw new Error(`unexpected ${url}`);
      refreshCalls += 1;
      active += 1;
      maxActive = Math.max(maxActive, active);
      await new Promise((resolve) => setTimeout(resolve, 10));
      active -= 1;
      return reply(200, { user: { id: 'u1', email: 'admin@example.com', roles: ['admin'] } });
    });
    vi.stubGlobal('fetch', fetchMock);
    vi.resetModules();
    const second = await import('./api');

    await Promise.all([refreshSession(), second.refreshSession()]);

    expect(refreshCalls).toBe(2);
    expect(maxActive).toBe(1);
    expect(lockNames).toEqual(['payments-admin-refresh', 'payments-admin-refresh']);
    Reflect.deleteProperty(navigator, 'locks');
  });
});

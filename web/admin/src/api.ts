import type {
  AdminUser,
  AuditList,
  AuditSource,
  ReviewList,
  ReviewTransferDetail,
  Transfer,
  TransferList,
  User,
  UserList,
} from './types';

export class ApiError extends Error {
  status: number;
  code: string;
  requestId?: string;
  fields?: Record<string, string>;

  constructor(
    status: number,
    code: string,
    message: string,
    fields?: Record<string, string>,
    requestId?: string,
  ) {
    super(message);
    this.name = 'ApiError';
    this.status = status;
    this.code = code;
    this.fields = fields;
    this.requestId = requestId;
  }
}

function readCookie(name: string): string {
  for (const pair of document.cookie.split(';')) {
    const [key, ...rest] = pair.trim().split('=');
    if (key === name) {
      return rest.join('=');
    }
  }
  return '';
}

function errorFrom(status: number, body: unknown): ApiError {
  const shape = (
    body as {
      error?: {
        code?: string;
        message?: string;
        fields?: Record<string, string>;
        request_id?: string;
      };
    } | null
  )?.error;
  return new ApiError(
    status,
    shape?.code ?? 'request_failed',
    shape?.message ?? `request failed (${status})`,
    shape?.fields,
    shape?.request_id,
  );
}

function isAuthEndpoint(path: string, method: string): boolean {
  return (
    path === '/api/session/refresh' ||
    path === '/api/session/logout' ||
    (path === '/api/session' && method === 'POST')
  );
}

function isSessionEndpoint(path: string): boolean {
  return path === '/api/session' || path.startsWith('/api/session/');
}

type SessionListener = (user: User | null) => void;

let sessionListener: SessionListener | null = null;

export function setSessionListener(listener: SessionListener | null): void {
  sessionListener = listener;
}

function notifySession(user: User | null): void {
  sessionListener?.(user);
}

async function request<T>(path: string, init: RequestInit = {}, retry = true): Promise<T> {
  const method = (init.method ?? 'GET').toUpperCase();
  const headers: Record<string, string> = {
    ...((init.headers as Record<string, string> | undefined) ?? {}),
  };
  if (init.body !== undefined) {
    headers['Content-Type'] = 'application/json';
  }
  if (method !== 'GET' && method !== 'HEAD') {
    const csrf = readCookie('admin_csrf');
    if (csrf) {
      headers['X-CSRF-Token'] = csrf;
    }
  }

  let response: Response;
  try {
    response = await fetch(path, {
      ...init,
      method,
      headers,
      credentials: 'same-origin',
    });
  } catch {
    throw new ApiError(0, 'network_error', '网络请求失败，请检查连接后重试');
  }

  if (response.status === 401 && retry && !isAuthEndpoint(path, method)) {
    try {
      await refreshSession();
    } catch (error) {
      notifySession(null);
      throw error;
    }
    return request<T>(path, init, false);
  }

  if (response.status === 403 && !isSessionEndpoint(path)) {
    try {
      await refreshSession();
    } catch {
      notifySession(null);
    }
  }

  if (response.status === 204) {
    return undefined as T;
  }
  const body = await response.json().catch(() => null);
  if (!response.ok) {
    throw errorFrom(response.status, body);
  }
  return body as T;
}

type LockManagerLike = {
  request<T>(name: string, callback: () => Promise<T>): Promise<T>;
};

async function withRefreshLock<T>(work: () => Promise<T>): Promise<T> {
  const locks = (navigator as Navigator & { locks?: LockManagerLike }).locks;
  if (!locks) {
    return work();
  }
  return locks.request('payments-admin-refresh', work);
}

let refreshInFlight: Promise<{ user: User }> | null = null;

export function refreshSession(): Promise<{ user: User }> {
  if (!refreshInFlight) {
    refreshInFlight = withRefreshLock(async () => {
      const headers: Record<string, string> = {};
      const csrf = readCookie('admin_csrf');
      if (csrf) {
        headers['X-CSRF-Token'] = csrf;
      }
      let response: Response;
      try {
        response = await fetch('/api/session/refresh', {
          method: 'POST',
          headers,
          credentials: 'same-origin',
        });
      } catch {
        throw new ApiError(0, 'network_error', '网络请求失败，请检查连接后重试');
      }
      const body = await response.json().catch(() => null);
      if (!response.ok) {
        throw errorFrom(response.status, body);
      }
      const session = body as { user: User };
      notifySession(session.user);
      return session;
    }).finally(() => {
      refreshInFlight = null;
    });
  }
  return refreshInFlight;
}

export function login(email: string, password: string): Promise<{ user: User }> {
  return request('/api/session', {
    method: 'POST',
    body: JSON.stringify({ email, password }),
  });
}

export function getSession(): Promise<{ user: User }> {
  return request('/api/session');
}

export function logout(): Promise<void> {
  return request('/api/session/logout', { method: 'POST' });
}

export function listReviews(cursor = '', limit?: number): Promise<ReviewList> {
  const params = new URLSearchParams({ cursor });
  if (limit !== undefined) {
    params.set('limit', String(limit));
  }
  return request(`/api/reviews?${params.toString()}`);
}

export function getReviewDetail(id: string): Promise<ReviewTransferDetail> {
  return request(`/api/reviews/${encodeURIComponent(id)}`);
}

export interface TransferQuery {
  state?: string;
  userId?: string;
  cursor?: string;
  limit?: number;
}

export function listTransfers(options: TransferQuery = {}): Promise<TransferList> {
  const params = new URLSearchParams();
  if (options.state) params.set('state', options.state);
  if (options.userId) params.set('user_id', options.userId);
  if (options.cursor) params.set('cursor', options.cursor);
  if (options.limit !== undefined) params.set('limit', String(options.limit));
  const query = params.toString();
  return request(`/api/transfers${query ? `?${query}` : ''}`);
}

export function approveTransfer(id: string, note: string): Promise<{ transfer: Transfer }> {
  return request(`/api/reviews/${encodeURIComponent(id)}/approve`, {
    method: 'POST',
    body: JSON.stringify({ note }),
  });
}

export function rejectTransfer(id: string, note: string): Promise<{ transfer: Transfer }> {
  return request(`/api/reviews/${encodeURIComponent(id)}/reject`, {
    method: 'POST',
    body: JSON.stringify({ note }),
  });
}

export interface UserQuery {
  query?: string;
  cursor?: string;
  limit?: number;
  role?: string;
}

export function listUsers(options: UserQuery = {}): Promise<UserList> {
  const params = new URLSearchParams();
  if (options.query) params.set('query', options.query);
  if (options.cursor) params.set('cursor', options.cursor);
  if (options.role) params.set('role', options.role);
  if (options.limit !== undefined) params.set('limit', String(options.limit));
  const search = params.toString();
  return request(`/api/users${search ? `?${search}` : ''}`);
}

export function setUserRoles(id: string, roles: string[]): Promise<{ user: AdminUser }> {
  return request(`/api/users/${encodeURIComponent(id)}/roles`, {
    method: 'PUT',
    body: JSON.stringify({ roles }),
  });
}

export interface AuditQuery {
  query?: string;
  cursor?: string;
  limit?: number;
  action?: string;
  from?: string;
  to?: string;
}

export function listAudit(source: AuditSource, options: AuditQuery = {}): Promise<AuditList> {
  const params = new URLSearchParams({ source });
  if (options.query) params.set('query', options.query);
  if (options.action) params.set('action', options.action);
  if (options.from) params.set('from', options.from);
  if (options.to) params.set('to', options.to);
  if (options.cursor) params.set('cursor', options.cursor);
  if (options.limit !== undefined) params.set('limit', String(options.limit));
  return request(`/api/audit?${params.toString()}`);
}

import { useEffect, useState } from 'react';
import { useNavigate } from 'react-router-dom';
import { listUsers, setUserRoles } from '../api';
import { useSession } from '../App';
import Modal from '../components/Modal';
import type { AdminUser } from '../types';

const ROLE_OPTIONS = [
  { value: 'admin', label: '管理员' },
  { value: 'reviewer', label: '审核员' },
] as const;

function roleLabel(role: string): string {
  return ROLE_OPTIONS.find((option) => option.value === role)?.label ?? role;
}

function formatTime(value: string): string {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString('zh-CN', { hour12: false });
}

export default function Users() {
  const { user: currentUser } = useSession();
  const navigate = useNavigate();
  const [queryInput, setQueryInput] = useState('');
  const [query, setQuery] = useState('');
  const [roleFilter, setRoleFilter] = useState('');
  const [users, setUsers] = useState<AdminUser[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [cursors, setCursors] = useState<string[]>(['']);
  const [pageIndex, setPageIndex] = useState(0);
  const [nextCursor, setNextCursor] = useState('');
  const [reloadKey, setReloadKey] = useState(0);
  const [editing, setEditing] = useState<AdminUser | null>(null);
  const [selectedRoles, setSelectedRoles] = useState<string[]>([]);
  const [modalError, setModalError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [status, setStatus] = useState<string | null>(null);

  useEffect(() => {
    const timer = window.setTimeout(() => {
      const trimmed = queryInput.trim();
      if (trimmed !== query) {
        setQuery(trimmed);
        setPageIndex(0);
        setCursors(['']);
        setStatus(null);
      }
    }, 250);
    return () => window.clearTimeout(timer);
  }, [queryInput, query]);

  useEffect(() => {
    let active = true;
    setLoading(true);
    setError(null);
    listUsers({ query, cursor: cursors[pageIndex] ?? '', role: roleFilter })
      .then((response) => {
        if (!active) return;
        setUsers(response.users);
        setNextCursor(response.next_cursor);
      })
      .catch((caught: unknown) => {
        if (!active) return;
        setError(caught instanceof Error ? caught.message : '加载失败');
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [query, roleFilter, cursors, pageIndex, reloadKey]);

  function changeRole(value: string) {
    setRoleFilter(value);
    setPageIndex(0);
    setCursors(['']);
    setStatus(null);
  }

  function edit(user: AdminUser) {
    setEditing(user);
    setSelectedRoles(user.roles);
    setModalError(null);
  }

  function toggleRole(role: string) {
    setSelectedRoles((current) =>
      current.includes(role) ? current.filter((value) => value !== role) : [...current, role],
    );
  }

  async function save() {
    if (!editing) return;
    const roles = ROLE_OPTIONS.map((option) => option.value).filter((role) =>
      selectedRoles.includes(role),
    );
    setSaving(true);
    setModalError(null);
    try {
      const response = await setUserRoles(editing.id, roles);
      setUsers((current) =>
        current.map((item) => (item.id === editing.id ? response.user : item)),
      );
      setEditing(null);
      setStatus('角色已更新');
    } catch (caught: unknown) {
      const fieldError = (caught as { fields?: Record<string, string> }).fields?.roles;
      setModalError(fieldError ?? (caught instanceof Error ? caught.message : '保存失败'));
    } finally {
      setSaving(false);
    }
  }

  function nextPage() {
    if (!nextCursor) return;
    setCursors((current) => {
      const updated = [...current];
      updated[pageIndex + 1] = nextCursor;
      return updated;
    });
    setPageIndex((current) => current + 1);
  }

  function previousPage() {
    if (pageIndex > 0) setPageIndex((current) => current - 1);
  }

  return (
    <section className="panel">
      <header className="page-head">
        <div className="page-head-copy">
          <p className="eyebrow">Access control</p>
          <h2>用户角色管理</h2>
          <p className="page-subtitle">
            搜索内部账号、维护管理员与审核员角色，并从用户行直接追踪审计记录。
          </p>
        </div>
        <div className="page-head-actions">
          <span className="meta-chip">本页 {users.length} 条</span>
          <button
            type="button"
            className="secondary"
            onClick={() => setReloadKey((key) => key + 1)}
          >
            刷新
          </button>
        </div>
      </header>
      <div className="filter-bar" aria-label="用户筛选">
        <div className="search-field">
          <label htmlFor="user-search">搜索邮箱</label>
          <input
            id="user-search"
            type="search"
            value={queryInput}
            onChange={(event) => setQueryInput(event.target.value)}
            placeholder="输入邮箱的一部分"
          />
        </div>
        <div className="search-field">
          <label htmlFor="user-role">角色</label>
          <select
            id="user-role"
            value={roleFilter}
            onChange={(event) => changeRole(event.target.value)}
          >
            <option value="">全部角色</option>
            <option value="admin">管理员</option>
            <option value="reviewer">审核员</option>
            <option value="none">无角色</option>
          </select>
        </div>
      </div>
      {status && (
        <p role="status" className="notice">
          {status}
        </p>
      )}
      {error && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
      {loading && users.length === 0 ? (
        <p className="muted empty-state">加载中…</p>
      ) : users.length === 0 ? (
        <p className="muted empty-state">暂无用户</p>
      ) : (
        <div className="table-scroll">
          <table>
            <thead>
              <tr>
                <th>邮箱</th>
                <th>用户 ID</th>
                <th>角色</th>
                <th>创建时间</th>
                <th>操作</th>
              </tr>
            </thead>
            <tbody>
              {users.map((user) => {
                const isSelf = currentUser?.id === user.id;
                return (
                  <tr key={user.id}>
                    <td>{user.email}</td>
                    <td>
                      <code>{user.id}</code>
                    </td>
                    <td>
                      {user.roles.length > 0 ? (
                        <div className="role-list">
                          {user.roles.map((role) => (
                            <span key={role} className="role-chip">
                              {roleLabel(role)}
                            </span>
                          ))}
                        </div>
                      ) : (
                        '—'
                      )}
                    </td>
                    <td className="cell-time">{formatTime(user.created_at)}</td>
                    <td>
                      <div className="actions">
                        <button
                          type="button"
                          className="secondary"
                          onClick={() => edit(user)}
                          disabled={isSelf}
                          title={isSelf ? '不能修改自己的角色' : undefined}
                        >
                          编辑角色
                        </button>
                        <button
                          type="button"
                          className="secondary"
                          onClick={() =>
                            navigate(`/audit?source=auth&query=${encodeURIComponent(user.id)}`)
                          }
                        >
                          审计记录
                        </button>
                      </div>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
      <div className="pagination">
        <span className="page-index">第 {pageIndex + 1} 页</span>
        <div className="pager-actions">
          <button
            type="button"
            className="secondary"
            onClick={previousPage}
            disabled={pageIndex === 0}
          >
            上一页
          </button>
          <button type="button" className="secondary" onClick={nextPage} disabled={!nextCursor}>
            下一页
          </button>
        </div>
      </div>
      {editing && (
        <Modal title="编辑角色" onClose={() => setEditing(null)}>
          <p className="muted modal-id">{editing.email}</p>
          <div className="role-options">
            {ROLE_OPTIONS.map((option) => (
              <label key={option.value} className="checkbox-label">
                <input
                  type="checkbox"
                  checked={selectedRoles.includes(option.value)}
                  onChange={() => toggleRole(option.value)}
                />
                {option.label}
              </label>
            ))}
          </div>
          {selectedRoles.length === 0 && (
            <p className="warning">保存后将撤销该用户的全部后台角色</p>
          )}
          {modalError && (
            <p role="alert" className="error">
              {modalError}
            </p>
          )}
          <div className="modal-actions">
            <button type="button" className="secondary" onClick={() => setEditing(null)}>
              取消
            </button>
            <button type="button" onClick={save} disabled={saving}>
              {saving ? '保存中…' : '保存'}
            </button>
          </div>
        </Modal>
      )}
    </section>
  );
}

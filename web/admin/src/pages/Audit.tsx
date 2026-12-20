import { useEffect, useRef, useState } from 'react';
import { useSearchParams } from 'react-router-dom';
import { listAudit } from '../api';
import type { AuditEntry, AuditSource } from '../types';

const SOURCES: { value: AuditSource; label: string }[] = [
  { value: 'auth', label: '用户角色' },
  { value: 'transfer', label: '转账审核' },
];

const ACTION_LABELS: Record<string, string> = {
  'user.roles.set': '修改用户角色',
  'transfer.approve': '批准转账',
  'transfer.reject': '拒绝转账',
};

function formatTime(value: string): string {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString('zh-CN', { hour12: false });
}

function actionLabel(action: string): string {
  return ACTION_LABELS[action] ?? action;
}

function formatDetails(details: unknown): string {
  if (details === null || details === undefined || details === '') return '—';
  if (typeof details === 'string') return details;
  try {
    return JSON.stringify(details);
  } catch {
    return String(details);
  }
}

function sourceFromParam(value: string | null): AuditSource {
  return value === 'transfer' ? 'transfer' : 'auth';
}

export default function Audit() {
  const [searchParams] = useSearchParams();
  const [source, setSource] = useState<AuditSource>(() =>
    sourceFromParam(searchParams.get('source')),
  );
  const [queryInput, setQueryInput] = useState(() => searchParams.get('query') ?? '');
  const [query, setQuery] = useState(() => (searchParams.get('query') ?? '').trim());
  const [entries, setEntries] = useState<AuditEntry[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [cursors, setCursors] = useState<string[]>(['']);
  const [pageIndex, setPageIndex] = useState(0);
  const [nextCursor, setNextCursor] = useState('');
  const [reloadKey, setReloadKey] = useState(0);
  const queryString = searchParams.toString();
  const lastQueryString = useRef(queryString);

  useEffect(() => {
    if (lastQueryString.current === queryString) return;
    lastQueryString.current = queryString;
    const nextSource = sourceFromParam(searchParams.get('source'));
    const nextQuery = searchParams.get('query') ?? '';
    setSource(nextSource);
    setQueryInput(nextQuery);
    setQuery(nextQuery.trim());
    setCursors(['']);
    setPageIndex(0);
    setEntries([]);
    setNextCursor('');
    setError(null);
    setLoading(true);
  }, [queryString, searchParams]);

  useEffect(() => {
    const timer = window.setTimeout(() => {
      const trimmed = queryInput.trim();
      if (trimmed !== query) {
        setQuery(trimmed);
        setCursors(['']);
        setPageIndex(0);
      }
    }, 250);
    return () => window.clearTimeout(timer);
  }, [queryInput, query]);

  useEffect(() => {
    let active = true;
    setLoading(true);
    setError(null);
    listAudit(source, query, cursors[pageIndex] ?? '')
      .then((response) => {
        if (!active) return;
        setEntries(response.entries);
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
  }, [source, query, cursors, pageIndex, reloadKey]);

  function selectSource(value: AuditSource) {
    if (value === source) return;
    setSource(value);
    setCursors(['']);
    setPageIndex(0);
    setQueryInput('');
    setQuery('');
    setEntries([]);
    setNextCursor('');
    setError(null);
    setLoading(true);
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
      <div className="toolbar">
        <h2>审计日志</h2>
        <div className="tabs" role="group" aria-label="审计来源">
          {SOURCES.map((option) => (
            <button
              key={option.value}
              type="button"
              className={option.value === source ? '' : 'secondary'}
              aria-pressed={option.value === source}
              onClick={() => selectSource(option.value)}
            >
              {option.label}
            </button>
          ))}
        </div>
        <div className="search-field">
          <label htmlFor="audit-search">搜索</label>
          <input
            id="audit-search"
            type="search"
            value={queryInput}
            onChange={(event) => setQueryInput(event.target.value)}
            placeholder="操作者、动作或目标"
          />
        </div>
        <button type="button" className="secondary" onClick={() => setReloadKey((key) => key + 1)}>
          刷新
        </button>
      </div>
      {error && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
      {loading && entries.length === 0 ? (
        <p className="muted">加载中…</p>
      ) : entries.length === 0 ? (
        <p className="muted">暂无审计记录</p>
      ) : (
        <div className="table-scroll">
          <table>
            <thead>
              <tr>
                <th>时间</th>
                <th>来源</th>
                <th>请求 ID</th>
                <th>链路 ID</th>
                <th>操作者</th>
                <th>动作</th>
                <th>目标</th>
                <th>详情</th>
              </tr>
            </thead>
            <tbody>
              {entries.map((entry) => (
                <tr key={entry.id}>
                  <td>{formatTime(entry.at)}</td>
                  <td>{entry.client || '—'}</td>
                  <td>
                    <code>{entry.request_id || '—'}</code>
                  </td>
                  <td>
                    <code>{entry.trace_id || '—'}</code>
                  </td>
                  <td>{entry.actor}</td>
                  <td title={entry.action}>{actionLabel(entry.action)}</td>
                  <td>{entry.target}</td>
                  <td>
                    <code className="details">{formatDetails(entry.details)}</code>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      <div className="pagination">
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
    </section>
  );
}

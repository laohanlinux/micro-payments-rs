import { useEffect, useRef, useState } from 'react';
import { useSearchParams } from 'react-router-dom';
import { listAudit } from '../api';
import type { AuditEntry, AuditSource } from '../types';

const SOURCES: { value: AuditSource; label: string }[] = [
  { value: 'auth', label: '用户角色' },
  { value: 'transfer', label: '转账审核' },
];

const ACTIONS: Record<AuditSource, { value: string; label: string }[]> = {
  auth: [{ value: 'user.roles.set', label: '修改用户角色' }],
  transfer: [
    { value: 'transfer.approve', label: '批准转账' },
    { value: 'transfer.reject', label: '拒绝转账' },
  ],
};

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

function actionFromParam(source: AuditSource, value: string | null): string {
  if (!value) return '';
  return ACTIONS[source].some((option) => option.value === value) ? value : '';
}

function dayStartIso(value: string): string {
  if (!value) return '';
  const date = new Date(`${value}T00:00:00`);
  return Number.isNaN(date.getTime()) ? '' : date.toISOString();
}

function dayEndIso(value: string): string {
  if (!value) return '';
  const date = new Date(`${value}T23:59:59.999`);
  return Number.isNaN(date.getTime()) ? '' : date.toISOString();
}

export default function Audit() {
  const [searchParams] = useSearchParams();
  const [source, setSource] = useState<AuditSource>(() =>
    sourceFromParam(searchParams.get('source')),
  );
  const [queryInput, setQueryInput] = useState(() => searchParams.get('query') ?? '');
  const [query, setQuery] = useState(() => (searchParams.get('query') ?? '').trim());
  const [actionFilter, setActionFilter] = useState(() =>
    actionFromParam(sourceFromParam(searchParams.get('source')), searchParams.get('action')),
  );
  const [fromDate, setFromDate] = useState(() => searchParams.get('from') ?? '');
  const [toDate, setToDate] = useState(() => searchParams.get('to') ?? '');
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
    setActionFilter(actionFromParam(nextSource, searchParams.get('action')));
    setFromDate(searchParams.get('from') ?? '');
    setToDate(searchParams.get('to') ?? '');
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
    listAudit(source, {
      query,
      cursor: cursors[pageIndex] ?? '',
      action: actionFilter,
      from: dayStartIso(fromDate),
      to: dayEndIso(toDate),
    })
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
  }, [source, query, actionFilter, fromDate, toDate, cursors, pageIndex, reloadKey]);

  function resetForFilter() {
    setCursors(['']);
    setPageIndex(0);
    setEntries([]);
    setNextCursor('');
    setError(null);
    setLoading(true);
  }

  function selectSource(value: AuditSource) {
    if (value === source) return;
    setSource(value);
    setQueryInput('');
    setQuery('');
    setActionFilter('');
    setFromDate('');
    setToDate('');
    resetForFilter();
  }

  function changeAction(value: string) {
    setActionFilter(value);
    resetForFilter();
  }

  function changeFromDate(value: string) {
    setFromDate(value);
    resetForFilter();
  }

  function changeToDate(value: string) {
    setToDate(value);
    resetForFilter();
  }

  function clearFilters() {
    setQueryInput('');
    setQuery('');
    setActionFilter('');
    setFromDate('');
    setToDate('');
    resetForFilter();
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
          <p className="eyebrow">Audit trail</p>
          <h2>审计日志</h2>
          <p className="page-subtitle">
            查看用户角色变更与转账审核动作，支持按来源、动作与日期范围筛选。
          </p>
        </div>
        <div className="page-head-actions">
          <span className="meta-chip">本页 {entries.length} 条</span>
          <div className="tabs" role="group" aria-label="审计来源">
            {SOURCES.map((option) => (
              <button
                key={option.value}
                type="button"
                className={option.value === source ? 'tab active' : 'tab'}
                aria-pressed={option.value === source}
                onClick={() => selectSource(option.value)}
              >
                {option.label}
              </button>
            ))}
          </div>
          <button
            type="button"
            className="secondary"
            onClick={() => setReloadKey((key) => key + 1)}
          >
            刷新
          </button>
        </div>
      </header>
      <div className="filter-bar" aria-label="审计筛选">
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
        <div className="search-field">
          <label htmlFor="audit-action">动作</label>
          <select
            id="audit-action"
            value={actionFilter}
            onChange={(event) => changeAction(event.target.value)}
          >
            <option value="">全部动作</option>
            {ACTIONS[source].map((option) => (
              <option key={option.value} value={option.value}>
                {option.label}
              </option>
            ))}
          </select>
        </div>
        <div className="search-field">
          <label htmlFor="audit-from">开始日期</label>
          <input
            id="audit-from"
            type="date"
            value={fromDate}
            onChange={(event) => changeFromDate(event.target.value)}
          />
        </div>
        <div className="search-field">
          <label htmlFor="audit-to">结束日期</label>
          <input
            id="audit-to"
            type="date"
            value={toDate}
            onChange={(event) => changeToDate(event.target.value)}
          />
        </div>
        <div className="filter-actions">
          <button type="button" className="secondary" onClick={clearFilters}>
            清空筛选
          </button>
        </div>
      </div>
      {error && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
      {loading && entries.length === 0 ? (
        <p className="muted empty-state">加载中…</p>
      ) : entries.length === 0 ? (
        <p className="muted empty-state">暂无审计记录</p>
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
                  <td className="cell-time">{formatTime(entry.at)}</td>
                  <td className="nowrap">{entry.client || '—'}</td>
                  <td>
                    <code>{entry.request_id || '—'}</code>
                  </td>
                  <td>
                    <code>{entry.trace_id || '—'}</code>
                  </td>
                  <td>{entry.actor}</td>
                  <td className="nowrap" title={entry.action}>
                    {actionLabel(entry.action)}
                  </td>
                  <td className="cell-id">{entry.target}</td>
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
    </section>
  );
}

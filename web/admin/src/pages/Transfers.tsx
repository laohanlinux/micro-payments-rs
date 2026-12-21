import { useEffect, useState } from 'react';
import { listTransfers } from '../api';
import TransferDetailModal from '../components/TransferDetailModal';
import { TRANSFER_STATES, formatAmount, formatTime, stateLabel } from '../format';
import type { ReviewTransfer } from '../types';

export default function Transfers() {
  const [stateFilter, setStateFilter] = useState('');
  const [userInput, setUserInput] = useState('');
  const [userId, setUserId] = useState('');
  const [transfers, setTransfers] = useState<ReviewTransfer[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [cursors, setCursors] = useState<string[]>(['']);
  const [pageIndex, setPageIndex] = useState(0);
  const [nextCursor, setNextCursor] = useState('');
  const [reloadKey, setReloadKey] = useState(0);
  const [detailTarget, setDetailTarget] = useState<ReviewTransfer | null>(null);

  useEffect(() => {
    const timer = window.setTimeout(() => {
      const trimmed = userInput.trim();
      if (trimmed !== userId) {
        setUserId(trimmed);
        setCursors(['']);
        setPageIndex(0);
      }
    }, 250);
    return () => window.clearTimeout(timer);
  }, [userInput, userId]);

  useEffect(() => {
    let active = true;
    setLoading(true);
    setError(null);
    listTransfers({
      state: stateFilter,
      userId,
      cursor: cursors[pageIndex] ?? '',
    })
      .then((response) => {
        if (!active) return;
        setTransfers(response.transfers);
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
  }, [stateFilter, userId, cursors, pageIndex, reloadKey]);

  function changeState(value: string) {
    setStateFilter(value);
    setCursors(['']);
    setPageIndex(0);
  }

  function clearFilters() {
    setStateFilter('');
    setUserInput('');
    setUserId('');
    setCursors(['']);
    setPageIndex(0);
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
          <p className="eyebrow">Transfer ledger</p>
          <h2>转账记录</h2>
          <p className="page-subtitle">
            按状态与用户筛选历史转账，查看风险决策与 saga 执行步骤。
          </p>
        </div>
        <div className="page-head-actions">
          <span className="meta-chip">本页 {transfers.length} 条</span>
          <button
            type="button"
            className="secondary"
            onClick={() => setReloadKey((key) => key + 1)}
          >
            刷新
          </button>
        </div>
      </header>
      <div className="filter-bar" aria-label="转账筛选">
        <div className="search-field">
          <label htmlFor="transfer-state">状态</label>
          <select
            id="transfer-state"
            value={stateFilter}
            onChange={(event) => changeState(event.target.value)}
          >
            <option value="">全部状态</option>
            {TRANSFER_STATES.map((state) => (
              <option key={state} value={state}>
                {stateLabel(state)}
              </option>
            ))}
          </select>
        </div>
        <div className="search-field">
          <label htmlFor="transfer-user">用户 ID</label>
          <input
            id="transfer-user"
            type="search"
            value={userInput}
            onChange={(event) => setUserInput(event.target.value)}
            placeholder="输入完整用户 UUID"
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
      {loading && transfers.length === 0 ? (
        <p className="muted empty-state">加载中…</p>
      ) : transfers.length === 0 ? (
        <p className="muted empty-state">暂无转账记录</p>
      ) : (
        <div className="table-scroll">
          <table>
            <thead>
              <tr>
                <th>创建时间</th>
                <th>转账 ID</th>
                <th>用户 ID</th>
                <th>状态</th>
                <th>金额</th>
                <th>钱包</th>
                <th>风险原因</th>
                <th>操作</th>
              </tr>
            </thead>
            <tbody>
              {transfers.map((item) => (
                <tr key={item.id}>
                  <td className="cell-time">{formatTime(item.created_at)}</td>
                  <td className="cell-id">{item.id}</td>
                  <td className="cell-id">{item.user_id}</td>
                  <td>
                    <span className="state-chip" data-state={item.state}>
                      {stateLabel(item.state)}
                    </span>
                  </td>
                  <td className="amount-cell">{formatAmount(item.amount, item.currency)}</td>
                  <td className="wallet-cell">
                    {item.from_wallet_id}
                    <br />
                    → {item.to_wallet_id}
                  </td>
                  <td className="risk-cell">
                    {item.risk_reasons.length > 0 ? item.risk_reasons.join('、') : '—'}
                  </td>
                  <td>
                    <button
                      type="button"
                      className="secondary"
                      onClick={() => setDetailTarget(item)}
                    >
                      详情
                    </button>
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
      {detailTarget && (
        <TransferDetailModal
          key={detailTarget.id}
          id={detailTarget.id}
          onClose={() => setDetailTarget(null)}
        />
      )}
    </section>
  );
}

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
      <div className="toolbar">
        <h2>转账记录</h2>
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
        <button type="button" className="secondary" onClick={clearFilters}>
          清空筛选
        </button>
        <button type="button" className="secondary" onClick={() => setReloadKey((key) => key + 1)}>
          刷新
        </button>
      </div>
      {error && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
      {loading && transfers.length === 0 ? (
        <p className="muted">加载中…</p>
      ) : transfers.length === 0 ? (
        <p className="muted">暂无转账记录</p>
      ) : (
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
                <td>{formatTime(item.created_at)}</td>
                <td>{item.id}</td>
                <td>{item.user_id}</td>
                <td>{stateLabel(item.state)}</td>
                <td>{formatAmount(item.amount, item.currency)}</td>
                <td>
                  {item.from_wallet_id}
                  <br />
                  → {item.to_wallet_id}
                </td>
                <td>{item.risk_reasons.length > 0 ? item.risk_reasons.join('、') : '—'}</td>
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

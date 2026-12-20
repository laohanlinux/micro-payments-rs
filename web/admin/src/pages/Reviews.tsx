import { useEffect, useState } from 'react';
import { approveTransfer, listReviews, rejectTransfer } from '../api';
import Modal from '../components/Modal';
import TransferDetailModal from '../components/TransferDetailModal';
import { formatAmount, formatTime } from '../format';
import type { ReviewTransfer } from '../types';

interface Selection {
  item: ReviewTransfer;
  approve: boolean;
}

export default function Reviews() {
  const [transfers, setTransfers] = useState<ReviewTransfer[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [status, setStatus] = useState<string | null>(null);
  const [cursors, setCursors] = useState<string[]>(['']);
  const [pageIndex, setPageIndex] = useState(0);
  const [nextCursor, setNextCursor] = useState('');
  const [reloadKey, setReloadKey] = useState(0);
  const [selection, setSelection] = useState<Selection | null>(null);
  const [note, setNote] = useState('');
  const [modalError, setModalError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [detailTarget, setDetailTarget] = useState<ReviewTransfer | null>(null);

  useEffect(() => {
    let active = true;
    setLoading(true);
    setError(null);
    listReviews(cursors[pageIndex] ?? '')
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
  }, [cursors, pageIndex, reloadKey]);

  function open(item: ReviewTransfer, approve: boolean) {
    setSelection({ item, approve });
    setNote('');
    setModalError(null);
  }

  async function submit() {
    if (!selection) return;
    const reason = note.trim();
    if (!reason) {
      setModalError('请填写审核原因');
      return;
    }
    setSaving(true);
    setModalError(null);
    try {
      if (selection.approve) {
        await approveTransfer(selection.item.id, reason);
      } else {
        await rejectTransfer(selection.item.id, reason);
      }
      setTransfers((current) => current.filter((item) => item.id !== selection.item.id));
      setSelection(null);
      setNotice(null);
      setStatus(selection.approve ? '已批准该转账' : '已拒绝该转账');
      setReloadKey((key) => key + 1);
    } catch (caught: unknown) {
      const statusCode = (caught as { status?: number }).status;
      if (statusCode === 409) {
        setSelection(null);
        setStatus(null);
        setNotice('该转账已被处理，列表已刷新');
        setReloadKey((key) => key + 1);
      } else {
        setModalError(caught instanceof Error ? caught.message : '操作失败');
      }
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
    setStatus(null);
    setNotice(null);
  }

  function previousPage() {
    if (pageIndex > 0) {
      setPageIndex((current) => current - 1);
      setStatus(null);
      setNotice(null);
    }
  }

  function startReview(approve: boolean) {
    const item = detailTarget;
    if (!item) return;
    setDetailTarget(null);
    open(item, approve);
  }

  return (
    <section className="panel">
      <div className="toolbar">
        <h2>待审核转账</h2>
        <button type="button" className="secondary" onClick={() => setReloadKey((key) => key + 1)}>
          刷新
        </button>
      </div>
      {status && (
        <p role="status" className="notice">
          {status}
        </p>
      )}
      {notice && (
        <p role="alert" className="error">
          {notice}
        </p>
      )}
      {error && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
      {loading && transfers.length === 0 ? (
        <p className="muted">加载中…</p>
      ) : transfers.length === 0 ? (
        <p className="muted">暂无待审核转账</p>
      ) : (
        <table>
          <thead>
            <tr>
              <th>转入审核时间</th>
              <th>转账 ID</th>
              <th>用户 ID</th>
              <th>金额</th>
              <th>钱包</th>
              <th>风险原因</th>
              <th>操作</th>
            </tr>
          </thead>
          <tbody>
            {transfers.map((item) => (
              <tr key={item.id}>
                <td>{formatTime(item.review_requested_at)}</td>
                <td>{item.id}</td>
                <td>{item.user_id}</td>
                <td>{formatAmount(item.amount, item.currency)}</td>
                <td>
                  {item.from_wallet_id}
                  <br />
                  → {item.to_wallet_id}
                </td>
                <td>{item.risk_reasons.length > 0 ? item.risk_reasons.join('、') : '—'}</td>
                <td>
                  <div className="actions">
                    <button
                      type="button"
                      className="secondary"
                      onClick={() => setDetailTarget(item)}
                    >
                      详情
                    </button>
                    <button type="button" onClick={() => open(item, true)}>
                      批准
                    </button>
                    <button type="button" className="secondary" onClick={() => open(item, false)}>
                      拒绝
                    </button>
                  </div>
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
      {selection && (
        <Modal
          title={selection.approve ? '批准转账' : '拒绝转账'}
          onClose={() => setSelection(null)}
        >
          <p className="muted">转账 {selection.item.id}</p>
          <dl className="detail-grid">
            <dt>金额</dt>
            <dd>{formatAmount(selection.item.amount, selection.item.currency)}</dd>
            <dt>用户 ID</dt>
            <dd>{selection.item.user_id}</dd>
            <dt>转出钱包</dt>
            <dd>{selection.item.from_wallet_id}</dd>
            <dt>转入钱包</dt>
            <dd>{selection.item.to_wallet_id}</dd>
            <dt>风险原因</dt>
            <dd>
              {selection.item.risk_reasons.length > 0
                ? selection.item.risk_reasons.join('、')
                : '—'}
            </dd>
          </dl>
          <label htmlFor="review-note">审核原因</label>
          <textarea
            id="review-note"
            rows={3}
            value={note}
            onChange={(event) => setNote(event.target.value)}
          />
          {modalError && (
            <p role="alert" className="error">
              {modalError}
            </p>
          )}
          <div className="pagination">
            <button type="button" className="secondary" onClick={() => setSelection(null)}>
              取消
            </button>
            <button type="button" onClick={submit} disabled={saving}>
              {saving ? '提交中…' : selection.approve ? '确认批准' : '确认拒绝'}
            </button>
          </div>
        </Modal>
      )}
      {detailTarget && (
        <TransferDetailModal
          key={detailTarget.id}
          id={detailTarget.id}
          onClose={() => setDetailTarget(null)}
          onApprove={() => startReview(true)}
          onReject={() => startReview(false)}
        />
      )}
    </section>
  );
}

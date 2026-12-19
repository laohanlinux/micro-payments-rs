import { useEffect, useRef, useState } from 'react';
import { approveTransfer, getReviewDetail, listReviews, rejectTransfer } from '../api';
import Modal from '../components/Modal';
import type { ReviewTransfer, ReviewTransferDetail } from '../types';

const STATE_LABELS: Record<string, string> = {
  pending: '待处理',
  in_review: '待审核',
  funds_held: '资金冻结',
  completed: '已完成',
  compensating: '补偿中',
  failed: '失败',
  reversed: '已冲正',
};

const DECISION_LABELS: Record<string, string> = {
  allow: '放行',
  review: '转人工审核',
  deny: '拒绝',
  approve: '批准',
  reject: '拒绝',
};

const OUTCOME_LABELS: Record<string, string> = {
  succeeded: '成功',
  rejected: '被拒绝',
  failed: '失败',
};

function formatAmount(amount: number, currency: string): string {
  return `${(amount / 100).toFixed(2)} ${currency}`;
}

function formatTime(value: string): string {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString('zh-CN', { hour12: false });
}

function stateLabel(state: string): string {
  return STATE_LABELS[state] ?? state;
}

function decisionLabel(decision: string): string {
  return DECISION_LABELS[decision] ?? decision;
}

function outcomeLabel(outcome: string): string {
  return OUTCOME_LABELS[outcome] ?? outcome;
}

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
  const [detail, setDetail] = useState<ReviewTransferDetail | null>(null);
  const [detailLoading, setDetailLoading] = useState(false);
  const [detailError, setDetailError] = useState<string | null>(null);
  const detailRequest = useRef(0);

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

  function openDetail(item: ReviewTransfer) {
    const request = ++detailRequest.current;
    setDetailTarget(item);
    setDetail(null);
    setDetailError(null);
    setDetailLoading(true);
    getReviewDetail(item.id)
      .then((response) => {
        if (detailRequest.current === request) setDetail(response);
      })
      .catch((caught: unknown) => {
        if (detailRequest.current === request) {
          setDetailError(caught instanceof Error ? caught.message : '加载详情失败');
        }
      })
      .finally(() => {
        if (detailRequest.current === request) setDetailLoading(false);
      });
  }

  function closeDetail() {
    detailRequest.current += 1;
    setDetailTarget(null);
    setDetail(null);
    setDetailError(null);
    setDetailLoading(false);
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
                    <button type="button" className="secondary" onClick={() => openDetail(item)}>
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
        <Modal title="转账详情" onClose={closeDetail} wide>
          <p className="muted">转账 {detailTarget.id}</p>
          {detailLoading && <p className="muted">加载中…</p>}
          {detailError && (
            <p role="alert" className="error">
              {detailError}
            </p>
          )}
          {detail && (
            <>
              <dl className="detail-grid">
                <dt>状态</dt>
                <dd>{stateLabel(detail.state)}</dd>
                <dt>金额</dt>
                <dd>{formatAmount(detail.amount, detail.currency)}</dd>
                <dt>用户 ID</dt>
                <dd>{detail.user_id}</dd>
                <dt>转出钱包</dt>
                <dd>{detail.from_wallet_id}</dd>
                <dt>转入钱包</dt>
                <dd>{detail.to_wallet_id}</dd>
                <dt>审核请求时间</dt>
                <dd>{formatTime(detail.review_requested_at)}</dd>
                <dt>创建时间</dt>
                <dd>{formatTime(detail.created_at)}</dd>
                <dt>更新时间</dt>
                <dd>{formatTime(detail.updated_at)}</dd>
                {detail.failure_reason && (
                  <>
                    <dt>失败原因</dt>
                    <dd>{detail.failure_reason}</dd>
                  </>
                )}
                <dt>风险原因</dt>
                <dd>
                  {detail.risk_reasons.length > 0 ? detail.risk_reasons.join('、') : '—'}
                </dd>
              </dl>
              <h3>风险决策</h3>
              {detail.risk_decisions.length === 0 ? (
                <p className="muted">暂无风险决策</p>
              ) : (
                <table>
                  <thead>
                    <tr>
                      <th>时间</th>
                      <th>决策</th>
                      <th>决策者</th>
                      <th>原因</th>
                      <th>备注</th>
                    </tr>
                  </thead>
                  <tbody>
                    {detail.risk_decisions.map((decision, index) => (
                      <tr key={`${decision.created_at}-${index}`}>
                        <td>{formatTime(decision.created_at)}</td>
                        <td>{decisionLabel(decision.decision)}</td>
                        <td>{decision.decided_by}</td>
                        <td>
                          {decision.reasons.length > 0 ? decision.reasons.join('、') : '—'}
                        </td>
                        <td>{decision.note || '—'}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
              <h3>执行步骤</h3>
              {detail.steps.length === 0 ? (
                <p className="muted">暂无执行步骤</p>
              ) : (
                <table>
                  <thead>
                    <tr>
                      <th>时间</th>
                      <th>步骤</th>
                      <th>结果</th>
                      <th>详情</th>
                    </tr>
                  </thead>
                  <tbody>
                    {detail.steps.map((step, index) => (
                      <tr key={`${step.created_at}-${index}`}>
                        <td>{formatTime(step.created_at)}</td>
                        <td>{step.step}</td>
                        <td>{outcomeLabel(step.outcome)}</td>
                        <td>{step.detail || '—'}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
            </>
          )}
        </Modal>
      )}
    </section>
  );
}

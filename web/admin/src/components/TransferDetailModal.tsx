import { useEffect, useState } from 'react';
import { getReviewDetail } from '../api';
import {
  decisionLabel,
  formatAmount,
  formatTime,
  outcomeLabel,
  stateLabel,
} from '../format';
import type { ReviewTransferDetail } from '../types';
import Modal from './Modal';

interface TransferDetailModalProps {
  id: string;
  onClose: () => void;
  onApprove?: () => void;
  onReject?: () => void;
}

export default function TransferDetailModal({
  id,
  onClose,
  onApprove,
  onReject,
}: TransferDetailModalProps) {
  const [detail, setDetail] = useState<ReviewTransferDetail | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    setDetail(null);
    setError(null);
    setLoading(true);
    getReviewDetail(id)
      .then((response) => {
        if (active) setDetail(response);
      })
      .catch((caught: unknown) => {
        if (active) setError(caught instanceof Error ? caught.message : '加载详情失败');
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [id]);

  return (
    <Modal title="转账详情" onClose={onClose} wide>
      <p className="muted modal-id">转账 {id}</p>
      {loading && <p className="muted">加载中…</p>}
      {error && (
        <p role="alert" className="error">
          {error}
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
            <dd>{detail.risk_reasons.length > 0 ? detail.risk_reasons.join('、') : '—'}</dd>
          </dl>
          <h3>风险决策</h3>
          {detail.risk_decisions.length === 0 ? (
            <p className="muted">暂无风险决策</p>
          ) : (
            <div className="table-scroll">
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
                      <td className="cell-time">{formatTime(decision.created_at)}</td>
                      <td>{decisionLabel(decision.decision)}</td>
                      <td>{decision.decided_by}</td>
                      <td>{decision.reasons.length > 0 ? decision.reasons.join('、') : '—'}</td>
                      <td>{decision.note || '—'}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
          <h3>执行步骤</h3>
          {detail.steps.length === 0 ? (
            <p className="muted">暂无执行步骤</p>
          ) : (
            <div className="table-scroll">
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
                      <td className="cell-time">{formatTime(step.created_at)}</td>
                      <td>{step.step}</td>
                      <td>{outcomeLabel(step.outcome)}</td>
                      <td>{step.detail || '—'}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </>
      )}
      {detail && detail.state === 'in_review' && (onApprove || onReject) && (
        <div className="modal-actions">
          {onReject && (
            <button type="button" className="secondary" onClick={onReject}>
              拒绝
            </button>
          )}
          {onApprove && (
            <button type="button" onClick={onApprove}>
              批准
            </button>
          )}
        </div>
      )}
    </Modal>
  );
}

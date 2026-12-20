import { beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { ReviewTransfer } from '../types';

const listReviews = vi.fn();
const approveTransfer = vi.fn();
const rejectTransfer = vi.fn();
const getReviewDetail = vi.fn();

vi.mock('../api', () => ({
  listReviews: (...args: unknown[]) => listReviews(...args),
  approveTransfer: (...args: unknown[]) => approveTransfer(...args),
  rejectTransfer: (...args: unknown[]) => rejectTransfer(...args),
  getReviewDetail: (...args: unknown[]) => getReviewDetail(...args),
}));

import Reviews from './Reviews';

function item(id: string, reason = 'high amount'): ReviewTransfer {
  return {
    id,
    user_id: '66666666-6666-4666-8666-666666666666',
    from_wallet_id: '11111111-1111-4111-8111-111111111111',
    to_wallet_id: '22222222-2222-4222-8222-222222222222',
    amount: 1500,
    currency: 'USD',
    state: 'in_review',
    failure_reason: '',
    risk_reasons: [reason],
    review_requested_at: '2023-11-14T22:16:40Z',
    created_at: '2023-11-14T22:13:20Z',
    updated_at: '2023-11-14T22:15:00Z',
  };
}

describe('transfer review page', () => {
  beforeEach(() => {
    listReviews.mockReset();
    approveTransfer.mockReset();
    rejectTransfer.mockReset();
    getReviewDetail.mockReset();
    listReviews.mockResolvedValue({ transfers: [item('t1')], next_cursor: '' });
  });

  it('lists waiting transfers with amount and risk reasons', async () => {
    render(<Reviews />);
    expect(await screen.findByText('t1')).toBeInTheDocument();
    expect(screen.getByText('15.00 USD')).toBeInTheDocument();
    expect(screen.getByText('high amount')).toBeInTheDocument();
    expect(screen.getByText('66666666-6666-4666-8666-666666666666')).toBeInTheDocument();
  });

  it('requires a note and approves a transfer', async () => {
    approveTransfer.mockResolvedValue({
      transfer: { ...item('t1'), state: 'funds_held' },
    });
    listReviews
      .mockResolvedValueOnce({ transfers: [item('t1')], next_cursor: '' })
      .mockResolvedValueOnce({ transfers: [], next_cursor: '' });
    const user = userEvent.setup();
    render(<Reviews />);

    await user.click(await screen.findByRole('button', { name: '批准' }));
    const dialog = await screen.findByRole('dialog', { name: '批准转账' });
    expect(within(dialog).getByText('15.00 USD')).toBeInTheDocument();
    expect(
      within(dialog).getByText('66666666-6666-4666-8666-666666666666'),
    ).toBeInTheDocument();
    expect(within(dialog).getByText('high amount')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '确认批准' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('请填写审核原因');
    expect(approveTransfer).not.toHaveBeenCalled();

    await user.type(screen.getByLabelText('审核原因'), 'called Alice');
    await user.click(screen.getByRole('button', { name: '确认批准' }));

    await waitFor(() => expect(approveTransfer).toHaveBeenCalledWith('t1', 'called Alice'));
    expect(await screen.findByRole('status')).toHaveTextContent('已批准该转账');
    await waitFor(() => expect(listReviews).toHaveBeenCalledTimes(2));
    expect(screen.getByText('暂无待审核转账')).toBeInTheDocument();
  });

  it('rejects a transfer with a note', async () => {
    rejectTransfer.mockResolvedValue({
      transfer: { ...item('t1'), state: 'compensating' },
    });
    listReviews
      .mockResolvedValueOnce({ transfers: [item('t1')], next_cursor: '' })
      .mockResolvedValueOnce({ transfers: [], next_cursor: '' });
    const user = userEvent.setup();
    render(<Reviews />);

    await user.click(await screen.findByRole('button', { name: '拒绝' }));
    await user.type(screen.getByLabelText('审核原因'), 'wrong recipient');
    await user.click(screen.getByRole('button', { name: '确认拒绝' }));

    await waitFor(() => expect(rejectTransfer).toHaveBeenCalledWith('t1', 'wrong recipient'));
    expect(await screen.findByRole('status')).toHaveTextContent('已拒绝该转账');
  });

  it('shows a conflict and reloads the queue', async () => {
    const conflict = Object.assign(new Error('transfer is not in review'), { status: 409 });
    approveTransfer.mockRejectedValue(conflict);
    listReviews
      .mockResolvedValueOnce({ transfers: [item('t1')], next_cursor: '' })
      .mockResolvedValueOnce({ transfers: [], next_cursor: '' });
    const user = userEvent.setup();
    render(<Reviews />);

    await user.click(await screen.findByRole('button', { name: '批准' }));
    await user.type(screen.getByLabelText('审核原因'), 'late');
    await user.click(screen.getByRole('button', { name: '确认批准' }));

    expect(await screen.findByRole('alert')).toHaveTextContent('已被处理');
    await waitFor(() => expect(listReviews).toHaveBeenCalledTimes(2));
  });

  it('pages through cursors', async () => {
    listReviews
      .mockResolvedValueOnce({ transfers: [item('t1')], next_cursor: 'next-cursor' })
      .mockResolvedValueOnce({ transfers: [item('t2', 'new wallet')], next_cursor: '' });
    const user = userEvent.setup();
    render(<Reviews />);

    expect(await screen.findByText('t1')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '下一页' }));
    await waitFor(() => expect(listReviews).toHaveBeenLastCalledWith('next-cursor'));
    expect(await screen.findByText('t2')).toBeInTheDocument();
    expect(screen.getByText('new wallet')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '上一页' })).toBeEnabled();
  });

  it('shows transfer detail with risk decisions and saga steps', async () => {
    getReviewDetail.mockResolvedValue({
      ...item('t1'),
      risk_decisions: [
        {
          decision: 'review',
          reasons: ['high amount'],
          decided_by: 'risk engine',
          note: '',
          created_at: '2023-11-14T22:15:00Z',
        },
        {
          decision: 'approve',
          reasons: [],
          decided_by: 'reviewer-1',
          note: 'called Alice',
          created_at: '2023-11-14T22:16:00Z',
        },
      ],
      steps: [
        {
          step: 'hold',
          outcome: 'succeeded',
          detail: 'held',
          created_at: '2023-11-14T22:14:00Z',
        },
      ],
    });
    const user = userEvent.setup();
    render(<Reviews />);

    await user.click(await screen.findByRole('button', { name: '详情' }));
    const dialog = await screen.findByRole('dialog', { name: '转账详情' });
    expect(getReviewDetail).toHaveBeenCalledWith('t1');
    expect(await within(dialog).findByText('转人工审核')).toBeInTheDocument();
    expect(within(dialog).getByText('reviewer-1')).toBeInTheDocument();
    expect(within(dialog).getByText('called Alice')).toBeInTheDocument();
    expect(within(dialog).getByText('hold')).toBeInTheDocument();
    expect(within(dialog).getByText('成功')).toBeInTheDocument();
    expect(within(dialog).getByText('15.00 USD')).toBeInTheDocument();

    await user.keyboard('{Escape}');
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
  });

  it('shows detail errors without closing the dialog', async () => {
    getReviewDetail.mockRejectedValue(new Error('详情加载失败'));
    const user = userEvent.setup();
    render(<Reviews />);

    await user.click(await screen.findByRole('button', { name: '详情' }));
    const dialog = await screen.findByRole('dialog', { name: '转账详情' });
    expect(await within(dialog).findByRole('alert')).toHaveTextContent('详情加载失败');
    expect(within(dialog).queryByText('风险决策')).not.toBeInTheDocument();

    await user.click(within(dialog).getByRole('button', { name: '关闭' }));
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });

  it('shows empty history and failure reason in the detail dialog', async () => {
    getReviewDetail.mockResolvedValue({
      ...item('t1'),
      state: 'failed',
      failure_reason: 'insufficient funds',
      risk_decisions: [],
      steps: [],
    });
    const user = userEvent.setup();
    render(<Reviews />);

    await user.click(await screen.findByRole('button', { name: '详情' }));
    const dialog = await screen.findByRole('dialog', { name: '转账详情' });
    expect(await within(dialog).findByText('insufficient funds')).toBeInTheDocument();
    expect(within(dialog).getByText('失败', { selector: 'dd' })).toBeInTheDocument();
    expect(within(dialog).getByText('暂无风险决策')).toBeInTheDocument();
    expect(within(dialog).getByText('暂无执行步骤')).toBeInTheDocument();
    expect(within(dialog).queryByRole('button', { name: '批准' })).not.toBeInTheDocument();
    expect(within(dialog).queryByRole('button', { name: '拒绝' })).not.toBeInTheDocument();
  });

  it('starts review actions from the detail dialog', async () => {
    getReviewDetail.mockResolvedValue({
      ...item('t1'),
      risk_decisions: [],
      steps: [],
    });
    const user = userEvent.setup();
    render(<Reviews />);

    await user.click(await screen.findByRole('button', { name: '详情' }));
    const dialog = await screen.findByRole('dialog', { name: '转账详情' });
    await within(dialog).findByText('暂无风险决策');
    await user.click(within(dialog).getByRole('button', { name: '批准' }));

    const confirm = await screen.findByRole('dialog', { name: '批准转账' });
    expect(within(confirm).getByLabelText('审核原因')).toBeInTheDocument();
    expect(screen.queryByRole('dialog', { name: '转账详情' })).not.toBeInTheDocument();
  });
});

import { beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { ReviewTransfer } from '../types';

const listReviews = vi.fn();
const approveTransfer = vi.fn();
const rejectTransfer = vi.fn();

vi.mock('../api', () => ({
  listReviews: (...args: unknown[]) => listReviews(...args),
  approveTransfer: (...args: unknown[]) => approveTransfer(...args),
  rejectTransfer: (...args: unknown[]) => rejectTransfer(...args),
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
    const user = userEvent.setup();
    render(<Reviews />);

    await user.click(await screen.findByRole('button', { name: '批准' }));
    await user.click(screen.getByRole('button', { name: '确认批准' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('请填写审核原因');
    expect(approveTransfer).not.toHaveBeenCalled();

    await user.type(screen.getByLabelText('审核原因'), 'called Alice');
    await user.click(screen.getByRole('button', { name: '确认批准' }));

    await waitFor(() => expect(approveTransfer).toHaveBeenCalledWith('t1', 'called Alice'));
    await waitFor(() => expect(screen.queryByText('t1')).not.toBeInTheDocument());
    expect(screen.getByText('暂无待审核转账')).toBeInTheDocument();
  });

  it('rejects a transfer with a note', async () => {
    rejectTransfer.mockResolvedValue({
      transfer: { ...item('t1'), state: 'compensating' },
    });
    const user = userEvent.setup();
    render(<Reviews />);

    await user.click(await screen.findByRole('button', { name: '拒绝' }));
    await user.type(screen.getByLabelText('审核原因'), 'wrong recipient');
    await user.click(screen.getByRole('button', { name: '确认拒绝' }));

    await waitFor(() => expect(rejectTransfer).toHaveBeenCalledWith('t1', 'wrong recipient'));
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
});

import { beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { ReviewTransfer } from '../types';

const listTransfers = vi.fn();
const getReviewDetail = vi.fn();

vi.mock('../api', () => ({
  listTransfers: (...args: unknown[]) => listTransfers(...args),
  getReviewDetail: (...args: unknown[]) => getReviewDetail(...args),
}));

import Transfers from './Transfers';

function item(id: string, state = 'completed', reason = 'high amount'): ReviewTransfer {
  return {
    id,
    user_id: '66666666-6666-4666-8666-666666666666',
    from_wallet_id: '11111111-1111-4111-8111-111111111111',
    to_wallet_id: '22222222-2222-4222-8222-222222222222',
    amount: 1500,
    currency: 'USD',
    state,
    failure_reason: '',
    risk_reasons: [reason],
    review_requested_at: '2023-11-14T22:16:40Z',
    created_at: '2023-11-14T22:13:20Z',
    updated_at: '2023-11-14T22:15:00Z',
  };
}

describe('transfer history page', () => {
  beforeEach(() => {
    listTransfers.mockReset();
    getReviewDetail.mockReset();
    listTransfers.mockResolvedValue({ transfers: [item('t1')], next_cursor: '' });
  });

  it('lists transfer history with state, amount, and risk reasons', async () => {
    render(<Transfers />);

    const row = (await screen.findByText('t1')).closest('tr')!;
    expect(within(row).getByText('已完成')).toBeInTheDocument();
    expect(within(row).getByText('15.00 USD')).toBeInTheDocument();
    expect(within(row).getByText('high amount')).toBeInTheDocument();
    expect(
      within(row).getByText('66666666-6666-4666-8666-666666666666'),
    ).toBeInTheDocument();
    expect(listTransfers).toHaveBeenCalledWith({ state: '', userId: '', cursor: '' });
  });

  it('filters by state and user ID', async () => {
    const ui = userEvent.setup();
    render(<Transfers />);
    await screen.findByText('t1');

    await ui.selectOptions(screen.getByLabelText('状态'), 'failed');
    await waitFor(() =>
      expect(listTransfers).toHaveBeenLastCalledWith({
        state: 'failed',
        userId: '',
        cursor: '',
      }),
    );

    await ui.type(screen.getByLabelText('用户 ID'), '66666666');
    await waitFor(
      () =>
        expect(listTransfers).toHaveBeenLastCalledWith({
          state: 'failed',
          userId: '66666666',
          cursor: '',
        }),
      { timeout: 1500 },
    );

    await ui.click(screen.getByRole('button', { name: '清空筛选' }));
    await waitFor(() =>
      expect(listTransfers).toHaveBeenLastCalledWith({
        state: '',
        userId: '',
        cursor: '',
      }),
    );
  });

  it('pages through cursors', async () => {
    listTransfers
      .mockResolvedValueOnce({ transfers: [item('t1')], next_cursor: 'next-history' })
      .mockResolvedValueOnce({
        transfers: [item('t2', 'failed', 'risk declined')],
        next_cursor: '',
      });
    const ui = userEvent.setup();
    render(<Transfers />);

    expect(await screen.findByText('t1')).toBeInTheDocument();
    await ui.click(screen.getByRole('button', { name: '下一页' }));

    await waitFor(() =>
      expect(listTransfers).toHaveBeenLastCalledWith({
        state: '',
        userId: '',
        cursor: 'next-history',
      }),
    );
    expect(await screen.findByText('t2')).toBeInTheDocument();
    expect(screen.getByText('risk declined')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '上一页' })).toBeEnabled();
  });

  it('opens a read-only detail dialog for a historical transfer', async () => {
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
    const ui = userEvent.setup();
    render(<Transfers />);

    await ui.click(await screen.findByRole('button', { name: '详情' }));
    const dialog = await screen.findByRole('dialog', { name: '转账详情' });
    expect(getReviewDetail).toHaveBeenCalledWith('t1');
    expect(await within(dialog).findByText('转人工审核')).toBeInTheDocument();
    expect(within(dialog).getByText('hold')).toBeInTheDocument();
    expect(within(dialog).queryByRole('button', { name: '批准' })).not.toBeInTheDocument();
    expect(within(dialog).queryByRole('button', { name: '拒绝' })).not.toBeInTheDocument();
  });

  it('shows empty and error states', async () => {
    listTransfers.mockResolvedValueOnce({ transfers: [], next_cursor: '' });
    render(<Transfers />);
    expect(await screen.findByText('暂无转账记录')).toBeInTheDocument();

    listTransfers.mockRejectedValueOnce(new Error('查询失败'));
    render(<Transfers />);
    expect(await screen.findByRole('alert')).toHaveTextContent('查询失败');
  });
});

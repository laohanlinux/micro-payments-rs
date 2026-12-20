import { beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter } from 'react-router-dom';
import type { AuditEntry } from '../types';

const listAudit = vi.fn();

vi.mock('../api', () => ({
  listAudit: (...args: unknown[]) => listAudit(...args),
}));

import Audit from './Audit';

function entry(overrides: Partial<AuditEntry> = {}): AuditEntry {
  return {
    id: '7',
    at: '2023-11-14T22:16:40Z',
    actor: 'admin-1',
    action: 'user.roles.set',
    target: 'user-2',
    details: { before: [], after: ['reviewer'] },
    client: 'admin',
    request_id: 'req-1',
    trace_id: 'trace-1',
    ...overrides,
  };
}

function renderAudit(initial = '/audit') {
  return render(
    <MemoryRouter initialEntries={[initial]}>
      <Audit />
    </MemoryRouter>,
  );
}

describe('audit log page', () => {
  beforeEach(() => {
    listAudit.mockReset();
  });

  it('lists role change records with readable labels and details', async () => {
    listAudit.mockResolvedValue({ entries: [entry()], next_cursor: '' });
    renderAudit();

    expect(await screen.findByText('修改用户角色')).toBeInTheDocument();
    expect(screen.getByText('admin-1')).toBeInTheDocument();
    expect(screen.getByText('req-1')).toBeInTheDocument();
    expect(screen.getByText('trace-1')).toBeInTheDocument();
    expect(screen.getByText('user-2')).toBeInTheDocument();
    expect(screen.getByText('{"before":[],"after":["reviewer"]}')).toBeInTheDocument();
    expect(listAudit).toHaveBeenCalledWith('auth', '', '');
  });

  it('switches to transfer review records', async () => {
    listAudit.mockImplementation(async (source: string) => ({
      entries:
        source === 'auth'
          ? [entry()]
          : [
              entry({
                id: '9',
                actor: 'reviewer-1',
                action: 'transfer.approve',
                target: 'transfer-1',
                details: { note: 'called Alice' },
              }),
            ],
      next_cursor: '',
    }));
    const ui = userEvent.setup();
    renderAudit();

    expect(await screen.findByText('修改用户角色')).toBeInTheDocument();
    await ui.click(screen.getByRole('button', { name: '转账审核' }));

    expect(await screen.findByText('批准转账')).toBeInTheDocument();
    expect(screen.getByText('reviewer-1')).toBeInTheDocument();
    expect(screen.getByText('{"note":"called Alice"}')).toBeInTheDocument();
    await waitFor(() => expect(listAudit).toHaveBeenLastCalledWith('transfer', '', ''));
  });

  it('searches with a debounce', async () => {
    listAudit.mockResolvedValue({ entries: [entry()], next_cursor: '' });
    const ui = userEvent.setup();
    renderAudit();
    await screen.findByText('修改用户角色');

    await ui.type(screen.getByLabelText('搜索'), 'admin');
    await waitFor(
      () => expect(listAudit).toHaveBeenLastCalledWith('auth', 'admin', ''),
      { timeout: 1500 },
    );
  });

  it('pages through cursors', async () => {
    listAudit
      .mockResolvedValueOnce({ entries: [entry()], next_cursor: 'next-audit' })
      .mockResolvedValueOnce({
        entries: [
          entry({
            id: '8',
            action: 'transfer.reject',
            details: { note: 'wrong recipient' },
          }),
        ],
        next_cursor: '',
      });
    const ui = userEvent.setup();
    renderAudit();

    expect(await screen.findByText('修改用户角色')).toBeInTheDocument();
    await ui.click(screen.getByRole('button', { name: '下一页' }));

    await waitFor(() =>
      expect(listAudit).toHaveBeenLastCalledWith('auth', '', 'next-audit'),
    );
    expect(await screen.findByText('拒绝转账')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '上一页' })).toBeEnabled();
  });

  it('shows an empty state and request errors', async () => {
    listAudit.mockResolvedValueOnce({ entries: [], next_cursor: '' });
    renderAudit();
    expect(await screen.findByText('暂无审计记录')).toBeInTheDocument();

    listAudit.mockRejectedValueOnce(new Error('没有权限'));
    renderAudit();
    expect(await screen.findByRole('alert')).toHaveTextContent('没有权限');
  });

  it('clears stale entries and filters when switching sources', async () => {
    let resolveTransfer: (value: unknown) => void = () => {};
    const pending = new Promise((resolve) => {
      resolveTransfer = resolve;
    });
    listAudit.mockImplementation((source: string) =>
      source === 'auth'
        ? Promise.resolve({ entries: [entry()], next_cursor: '' })
        : pending,
    );
    const ui = userEvent.setup();
    renderAudit();

    expect(await screen.findByText('修改用户角色')).toBeInTheDocument();
    await ui.type(screen.getByLabelText('搜索'), 'admin');
    await waitFor(
      () => expect(listAudit).toHaveBeenLastCalledWith('auth', 'admin', ''),
      { timeout: 1500 },
    );

    await ui.click(screen.getByRole('button', { name: '转账审核' }));
    expect(screen.queryByText('修改用户角色')).not.toBeInTheDocument();
    expect(screen.getByText('加载中…')).toBeInTheDocument();
    expect(screen.getByLabelText('搜索')).toHaveValue('');
    await waitFor(() =>
      expect(listAudit).toHaveBeenLastCalledWith('transfer', '', ''),
    );

    resolveTransfer({
      entries: [
        entry({
          id: '10',
          actor: 'reviewer-2',
          action: 'transfer.reject',
          target: 'transfer-2',
          details: 'manual rejection',
        }),
      ],
      next_cursor: '',
    });
    expect(await screen.findByText('拒绝转账')).toBeInTheDocument();
    expect(screen.getByText('manual rejection')).toBeInTheDocument();
    expect(screen.getByText('reviewer-2')).toBeInTheDocument();
  });

  it('initializes source and search from the URL', async () => {
    listAudit.mockResolvedValue({
      entries: [entry({ action: 'transfer.approve', target: 'transfer-1' })],
      next_cursor: '',
    });
    renderAudit('/audit?source=transfer&query=transfer-1');

    expect(await screen.findByText('批准转账')).toBeInTheDocument();
    expect(screen.getByLabelText('搜索')).toHaveValue('transfer-1');
    expect(listAudit).toHaveBeenCalledWith('transfer', 'transfer-1', '');
  });
});

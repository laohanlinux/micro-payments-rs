import { beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter, Route, Routes, useLocation } from 'react-router-dom';
import type { AdminUser } from '../types';

const listUsers = vi.fn();
const setUserRoles = vi.fn();

vi.mock('../api', () => ({
  listUsers: (...args: unknown[]) => listUsers(...args),
  setUserRoles: (...args: unknown[]) => setUserRoles(...args),
}));

vi.mock('../App', () => ({
  useSession: () => ({
    user: { id: 'self', email: 'admin@example.com', roles: ['admin'] },
    setUser: vi.fn(),
  }),
}));

import Users from './Users';

function user(id: string, email: string, roles: string[]): AdminUser {
  return {
    id,
    email,
    roles,
    created_at: '2023-11-14T22:13:20Z',
  };
}

function LocationProbe() {
  const location = useLocation();
  return <p data-testid="location">{`${location.pathname}${location.search}`}</p>;
}

function renderUsers() {
  return render(
    <MemoryRouter initialEntries={['/users']}>
      <Routes>
        <Route path="/users" element={<Users />} />
        <Route path="*" element={<LocationProbe />} />
      </Routes>
    </MemoryRouter>,
  );
}

describe('users and roles page', () => {
  beforeEach(() => {
    listUsers.mockReset();
    setUserRoles.mockReset();
    listUsers.mockResolvedValue({
      users: [
        user('self', 'admin@example.com', ['admin']),
        user('u2', 'bob@example.com', ['reviewer']),
      ],
      next_cursor: '',
    });
  });

  it('lists users and searches by email', async () => {
    const found = user('u2', 'bob@example.com', ['reviewer']);
    listUsers.mockResolvedValueOnce({
      users: [user('self', 'admin@example.com', ['admin']), found],
      next_cursor: '',
    });
    listUsers.mockResolvedValueOnce({ users: [found], next_cursor: '' });

    const ui = userEvent.setup();
    renderUsers();
    expect(await screen.findByText('bob@example.com')).toBeInTheDocument();
    expect(screen.getByText('u2')).toBeInTheDocument();
    const bobRow = screen.getByText('bob@example.com').closest('tr')!;
    expect(within(bobRow).getByText('审核员')).toBeInTheDocument();

    await ui.type(screen.getByLabelText('搜索邮箱'), 'bob');
    await waitFor(
      () =>
        expect(listUsers).toHaveBeenLastCalledWith({
          query: 'bob',
          cursor: '',
          role: '',
        }),
      { timeout: 1500 },
    );
    await waitFor(() => expect(screen.queryByText('admin@example.com')).not.toBeInTheDocument());
    expect(screen.getByText('bob@example.com')).toBeInTheDocument();
  });

  it('does not allow editing your own roles', async () => {
    renderUsers();
    const ownRow = (await screen.findByText('admin@example.com')).closest('tr')!;
    const otherRow = screen.getByText('bob@example.com').closest('tr')!;
    expect(within(ownRow).getByRole('button', { name: '编辑角色' })).toBeDisabled();
    expect(within(otherRow).getByRole('button', { name: '编辑角色' })).toBeEnabled();
  });

  it('edits roles and updates the row', async () => {
    setUserRoles.mockResolvedValue({
      user: user('u2', 'bob@example.com', ['admin', 'reviewer']),
    });
    const ui = userEvent.setup();
    renderUsers();
    const row = (await screen.findByText('bob@example.com')).closest('tr')!;
    await ui.click(within(row).getByRole('button', { name: '编辑角色' }));

    expect(screen.getByLabelText('管理员')).not.toBeChecked();
    expect(screen.getByLabelText('审核员')).toBeChecked();
    await ui.click(screen.getByLabelText('管理员'));
    await ui.click(screen.getByRole('button', { name: '保存' }));

    await waitFor(() =>
      expect(setUserRoles).toHaveBeenCalledWith('u2', ['admin', 'reviewer']),
    );
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    expect(await screen.findByRole('status')).toHaveTextContent('角色已更新');
  });

  it('shows field errors from the role update', async () => {
    const failure = Object.assign(new Error('invalid input: roles'), {
      status: 422,
      fields: { roles: 'unknown role bad' },
    });
    setUserRoles.mockRejectedValue(failure);
    const ui = userEvent.setup();
    renderUsers();
    const row = (await screen.findByText('bob@example.com')).closest('tr')!;
    await ui.click(within(row).getByRole('button', { name: '编辑角色' }));
    await ui.click(screen.getByRole('button', { name: '保存' }));

    expect(await screen.findByRole('alert')).toHaveTextContent('unknown role bad');
    expect(screen.getByRole('dialog')).toBeInTheDocument();
  });

  it('links a user to their audit records', async () => {
    const ui = userEvent.setup();
    renderUsers();
    const row = (await screen.findByText('bob@example.com')).closest('tr')!;
    await ui.click(within(row).getByRole('button', { name: '审计记录' }));

    expect(screen.getByTestId('location')).toHaveTextContent('/audit?source=auth&query=u2');
  });

  it('filters users by role', async () => {
    listUsers.mockResolvedValueOnce({
      users: [
        user('self', 'admin@example.com', ['admin']),
        user('u2', 'bob@example.com', ['reviewer']),
      ],
      next_cursor: '',
    });
    listUsers.mockResolvedValueOnce({
      users: [user('u2', 'bob@example.com', ['reviewer'])],
      next_cursor: '',
    });
    const ui = userEvent.setup();
    renderUsers();
    await screen.findByText('bob@example.com');

    await ui.selectOptions(screen.getByLabelText('角色'), 'reviewer');
    await waitFor(() =>
      expect(listUsers).toHaveBeenLastCalledWith({
        query: '',
        cursor: '',
        role: 'reviewer',
      }),
    );
    expect(await screen.findByText('bob@example.com')).toBeInTheDocument();
  });

  it('warns before removing every role', async () => {
    const ui = userEvent.setup();
    renderUsers();
    const row = (await screen.findByText('bob@example.com')).closest('tr')!;
    await ui.click(within(row).getByRole('button', { name: '编辑角色' }));
    await ui.click(screen.getByLabelText('审核员'));

    expect(screen.getByText('保存后将撤销该用户的全部后台角色')).toBeInTheDocument();
  });
});

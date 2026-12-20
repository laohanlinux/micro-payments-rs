export type Role = 'admin' | 'reviewer';

export interface User {
  id: string;
  email: string;
  roles: string[];
}

export interface Transfer {
  id: string;
  from_wallet_id: string;
  to_wallet_id: string;
  amount: number;
  currency: string;
  state: string;
  failure_reason: string;
  created_at: string;
  updated_at: string;
}

export interface ReviewTransfer extends Transfer {
  user_id: string;
  risk_reasons: string[];
  review_requested_at: string;
}

export interface RiskDecision {
  decision: string;
  reasons: string[];
  decided_by: string;
  note: string;
  created_at: string;
}

export interface TransferStep {
  step: string;
  outcome: string;
  detail: string;
  created_at: string;
}

export interface ReviewTransferDetail extends ReviewTransfer {
  risk_decisions: RiskDecision[];
  steps: TransferStep[];
}

export type AuditSource = 'auth' | 'transfer';

export interface AuditEntry {
  id: string;
  at: string;
  actor: string;
  action: string;
  target: string;
  details: unknown;
  client: string;
  request_id: string;
  trace_id: string;
}

export interface AuditList {
  entries: AuditEntry[];
  next_cursor: string;
}

export interface AdminUser {
  id: string;
  email: string;
  roles: string[];
  created_at: string;
}

export interface ReviewList {
  transfers: ReviewTransfer[];
  next_cursor: string;
}

export interface TransferList {
  transfers: ReviewTransfer[];
  next_cursor: string;
}

export interface UserList {
  users: AdminUser[];
  next_cursor: string;
}

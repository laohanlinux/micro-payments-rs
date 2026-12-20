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

export const TRANSFER_STATES = [
  'pending',
  'in_review',
  'funds_held',
  'completed',
  'compensating',
  'failed',
  'reversed',
] as const;

export function formatAmount(amount: number, currency: string): string {
  return `${(amount / 100).toFixed(2)} ${currency}`;
}

export function formatTime(value: string): string {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString('zh-CN', { hour12: false });
}

export function stateLabel(state: string): string {
  return STATE_LABELS[state] ?? state;
}

export function decisionLabel(decision: string): string {
  return DECISION_LABELS[decision] ?? decision;
}

export function outcomeLabel(outcome: string): string {
  return OUTCOME_LABELS[outcome] ?? outcome;
}

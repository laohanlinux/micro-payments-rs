import currencies from '../../../contracts/currencies.json';

const MINOR_EXPONENTS = currencies as Record<string, number>;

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

export function minorExponentFor(currency: string): number | undefined {
  return MINOR_EXPONENTS[currency];
}

export function formatAmount(amount: number, currency: string): string {
  const exponent = minorExponentFor(currency);
  if (exponent === undefined || !Number.isSafeInteger(amount)) {
    return `${amount} ${currency}`;
  }

  const sign = amount < 0 ? '-' : '';
  const digits = Math.abs(amount).toString();
  if (exponent === 0) {
    return `${sign}${digits} ${currency}`;
  }

  const padded = digits.padStart(exponent + 1, '0');
  const split = padded.length - exponent;
  return `${sign}${padded.slice(0, split)}.${padded.slice(split)} ${currency}`;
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

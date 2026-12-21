import { describe, expect, it } from 'vitest';
import { formatAmount, minorExponentFor } from './format';

describe('formatAmount', () => {
  it('formats currencies using the shared minor-unit contract', () => {
    expect(formatAmount(1500, 'USD')).toBe('15.00 USD');
    expect(formatAmount(-5, 'USD')).toBe('-0.05 USD');
    expect(formatAmount(0, 'EUR')).toBe('0.00 EUR');
    expect(formatAmount(1500, 'JPY')).toBe('1500 JPY');
    expect(formatAmount(1500, 'KWD')).toBe('1.500 KWD');
    expect(formatAmount(123456789, 'EUR')).toBe('1234567.89 EUR');
  });

  it('exposes the contract exponents', () => {
    expect(minorExponentFor('JPY')).toBe(0);
    expect(minorExponentFor('KWD')).toBe(3);
    expect(minorExponentFor('CAD')).toBeUndefined();
  });

  it('does not guess precision for unknown currencies', () => {
    expect(formatAmount(1500, 'CAD')).toBe('1500 CAD');
  });
});

use num_bigint::BigInt;
use thiserror::Error;

use crate::money::{Currency, Money, Rate};

const RATE_DECIMALS: u32 = 10;
const BASIS_POINTS: i64 = 10_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rounding {
    Down,
    Up,
}

pub fn convert(
    amount: Money,
    to: Currency,
    rate: Rate,
    rounding: Rounding,
) -> Result<Money, FxError> {
    let (numerator, denominator) = factor(amount.currency(), to, rate)?;
    let minor = mul_div(amount.minor(), &numerator, &denominator, rounding)?;

    Ok(Money::new(minor, to))
}

pub fn cost(target: Money, from: Currency, rate: Rate) -> Result<Money, FxError> {
    let (numerator, denominator) = factor(from, target.currency(), rate)?;
    let minor = mul_div(target.minor(), &denominator, &numerator, Rounding::Up)?;

    Ok(Money::new(minor, from))
}

pub fn fee(amount: Money, basis_points: i64) -> Result<Money, FxError> {
    if basis_points < 0 {
        return Err(FxError::InvalidBasisPoints(basis_points));
    }

    let numerator =
        BigInt::from(amount.minor()) * BigInt::from(basis_points) + BigInt::from(BASIS_POINTS - 1);
    let fee = numerator / BigInt::from(BASIS_POINTS);

    i64::try_from(fee)
        .map(|minor| Money::new(minor, amount.currency()))
        .map_err(|_| FxError::AmountTooLarge)
}

pub fn format(amount: Money) -> Result<String, FxError> {
    let minor = amount.minor();
    let currency = amount.currency();
    let exponent = currency
        .minor_exponent()
        .ok_or(FxError::UnsupportedCurrency(currency))? as usize;
    let sign = if minor < 0 { "-" } else { "" };
    let digits = minor.unsigned_abs().to_string();

    if exponent == 0 {
        return Ok(format!("{sign}{digits}"));
    }

    let digits = if digits.len() <= exponent {
        format!("{}{}", "0".repeat(exponent + 1 - digits.len()), digits)
    } else {
        digits
    };
    let split = digits.len() - exponent;

    Ok(format!("{sign}{}.{}", &digits[..split], &digits[split..]))
}

fn factor(from: Currency, to: Currency, rate: Rate) -> Result<(BigInt, BigInt), FxError> {
    let from_exponent = from
        .minor_exponent()
        .ok_or(FxError::UnsupportedCurrency(from))?;
    let to_exponent = to
        .minor_exponent()
        .ok_or(FxError::UnsupportedCurrency(to))?;
    let numerator = BigInt::from(rate.scaled()) * pow10(to_exponent);
    let denominator = pow10(RATE_DECIMALS + from_exponent);

    Ok((numerator, denominator))
}

fn mul_div(
    amount: i64,
    numerator: &BigInt,
    denominator: &BigInt,
    rounding: Rounding,
) -> Result<i64, FxError> {
    let product = BigInt::from(amount) * numerator;
    let mut quotient = &product / denominator;
    let remainder = &product % denominator;

    if rounding == Rounding::Up && remainder > BigInt::from(0) {
        quotient += BigInt::from(1);
    }

    i64::try_from(quotient).map_err(|_| FxError::AmountTooLarge)
}

fn pow10(exponent: u32) -> BigInt {
    let mut value = BigInt::from(1_u8);
    for _ in 0..exponent {
        value *= 10_u8;
    }
    value
}

#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
pub enum FxError {
    #[error("fx: amount too large")]
    AmountTooLarge,
    #[error("fx: basis points cannot be negative: {0}")]
    InvalidBasisPoints(i64),
    #[error("fx: unsupported currency: {0}")]
    UnsupportedCurrency(Currency),
}

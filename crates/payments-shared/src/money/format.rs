//! Exact human-readable formatting for amounts in minor units.

use thiserror::Error;

use crate::money::{Currency, CurrencyError, Money};

#[derive(Debug, Error, Eq, PartialEq)]
pub enum MoneyFormatError {
    #[error(transparent)]
    InvalidCurrency(#[from] CurrencyError),
    #[error("unsupported currency: {0}")]
    UnsupportedCurrency(Currency),
}

/// Formats an amount using the currency's minor-unit exponent.
pub fn format(amount: Money) -> Result<String, MoneyFormatError> {
    let minor = amount.minor();
    let currency = amount.currency();
    let exponent = currency
        .minor_exponent()
        .ok_or(MoneyFormatError::UnsupportedCurrency(currency))? as usize;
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

/// Parses a currency code and formats an amount in its minor units.
pub fn format_minor_units(amount: i64, currency: &str) -> Result<String, MoneyFormatError> {
    let currency = Currency::try_from(currency)?;
    format(Money::new(amount, currency))
}

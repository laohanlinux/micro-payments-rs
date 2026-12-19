use std::{collections::HashMap, future::Future, pin::Pin};

use thiserror::Error;

use crate::money::{Currency, CurrencyError, Rate, RateError};

#[derive(Debug, Error)]
pub enum ProviderError {
    #[error("fx: no rate for {from}/{to}")]
    NoRate { from: Currency, to: Currency },
    #[error("fx: invalid currency pair {0:?}")]
    InvalidPair(String),
    #[error("fx: invalid currency: {0}")]
    Currency(#[from] CurrencyError),
    #[error("fx: invalid rate: {0}")]
    Rate(#[from] RateError),
    #[error("fx: invalid development rates: {0}")]
    Json(#[from] serde_json::Error),
    #[error("fx: the development rates can't price real money: configure a provider")]
    DevRatesInProduction,
}

/// A source of current mid-market exchange rates.
pub trait Provider: Send + Sync {
    fn rate<'a>(
        &'a self,
        from: Currency,
        to: Currency,
    ) -> Pin<Box<dyn Future<Output = Result<Rate, ProviderError>> + Send + 'a>>;
}

/// A provider with fixed rates by pair, for development and tests.
#[derive(Clone, Debug, Default)]
pub struct Static {
    rates: HashMap<(Currency, Currency), Rate>,
}

impl Static {
    pub fn from_json(json: &str) -> Result<Self, ProviderError> {
        let rates: HashMap<String, String> = serde_json::from_str(json)?;
        let mut parsed = HashMap::with_capacity(rates.len());
        for (pair, rate) in rates {
            let (from, to) = pair
                .split_once('/')
                .ok_or_else(|| ProviderError::InvalidPair(pair.clone()))?;
            let from = Currency::try_from(from)?;
            let to = Currency::try_from(to)?;
            let rate = Rate::parse(&rate)?;
            parsed.insert((from, to), rate);
        }
        Ok(Self { rates: parsed })
    }
}

impl Provider for Static {
    fn rate<'a>(
        &'a self,
        from: Currency,
        to: Currency,
    ) -> Pin<Box<dyn Future<Output = Result<Rate, ProviderError>> + Send + 'a>> {
        Box::pin(async move {
            self.rates
                .get(&(from, to))
                .copied()
                .ok_or(ProviderError::NoRate { from, to })
        })
    }
}

/// Development rates built into the binary, refused in production.
pub fn dev_rates(env: &str) -> Result<Static, ProviderError> {
    if env == "production" {
        return Err(ProviderError::DevRatesInProduction);
    }
    Static::from_json(include_str!("devrates.json"))
}

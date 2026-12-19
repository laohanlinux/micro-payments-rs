//! Gathering a transfer's risk signals, then asking the risk engine.

use std::{sync::Arc, time::Duration};

use chrono::Utc;
use uuid::Uuid;

use crate::{
    money::{Currency, FxError, Money, Provider, ProviderError, Rounding, convert},
    platform::errors::AppError,
    transfer::{
        model::{Transfer, rejection},
        risk::{self, Assessment, Engine, Recent, Signals},
        store::Store,
        velocity::Velocity,
        wallet::WalletInfo,
    },
};

/// Decides whether a transfer may go ahead.
#[rust_micro::async_trait]
pub trait Screener: Send + Sync {
    async fn screen(&self, transfer: &Transfer) -> Result<Assessment, AppError>;
}

/// Gathers a transfer's signals, then asks the risk engine.
pub struct RiskScreener {
    pub engine: Engine,
    pub velocity: Option<Velocity>,
    pub wallets: Option<Arc<dyn WalletInfo>>,
    pub store: Option<Store>,
    pub rates: Arc<dyn Provider>,
}

impl RiskScreener {
    pub fn new(
        engine: Engine,
        velocity: Option<Velocity>,
        wallets: Option<Arc<dyn WalletInfo>>,
        store: Option<Store>,
        rates: Arc<dyn Provider>,
    ) -> Self {
        Self {
            engine,
            velocity,
            wallets,
            store,
            rates,
        }
    }

    /// `transfer`'s amount in US cents, rounded up: our limits are in
    /// dollars, and every currency is measured against the same ones.
    async fn in_dollars(&self, transfer: &Transfer) -> Result<i64, AppError> {
        if transfer.currency == "USD" {
            return Ok(transfer.amount);
        }
        let from = Currency::try_from(transfer.currency.as_str())
            .map_err(|_| rejection("unsupported_currency"))?;
        let rate = self
            .rates
            .rate(from, Currency::USD)
            .await
            .map_err(|error| match error {
                ProviderError::NoRate { .. } | ProviderError::Currency(_) => {
                    rejection("unsupported_currency")
                }
                other => AppError::internal(std::io::Error::other(other.to_string())),
            })?;
        let converted = convert(
            Money::new(transfer.amount, from),
            Currency::USD,
            rate,
            Rounding::Up,
        )
        .map_err(|error| match error {
            FxError::UnsupportedCurrency(_) => rejection("unsupported_currency"),
            FxError::AmountTooLarge => rejection("amount_too_large"),
            other => AppError::internal(std::io::Error::other(other.to_string())),
        })?;
        Ok(converted.minor())
    }
}

#[rust_micro::async_trait]
impl Screener for RiskScreener {
    async fn screen(&self, transfer: &Transfer) -> Result<Assessment, AppError> {
        let amount = self.in_dollars(transfer).await?;
        let wallets = self.wallets.as_ref().ok_or_else(|| {
            AppError::internal(std::io::Error::other("wallet info is not configured"))
        })?;
        let wallet = wallets.describe_wallet(transfer.to).await?;
        let store = self.store.as_ref().ok_or_else(|| {
            AppError::internal(std::io::Error::other("transfer store is not configured"))
        })?;
        let paid = store.paid_before(transfer.user_id, transfer.to).await?;
        let receiver_age = Utc::now()
            .signed_duration_since(wallet.created_at)
            .to_std()
            .unwrap_or(Duration::ZERO);
        let mut signals = Signals {
            amount,
            recent: Recent::default(),
            recent_unknown: false,
            receiver_frozen: wallet.frozen,
            receiver_age,
            paid_before: paid,
        };
        if let Some(velocity) = &self.velocity {
            match velocity.record(transfer.user_id, transfer.id, amount).await {
                Ok(recent) => signals.recent = recent,
                Err(error) => {
                    // Never fail open with money, and never let a cache outage
                    // stop every payment: without Redis, the rules send it to review.
                    tracing::warn!(
                        transfer = %transfer.id,
                        %error,
                        "velocity unavailable"
                    );
                    signals.recent_unknown = true;
                }
            }
        }
        Ok(self.engine.evaluate(&signals))
    }
}

#[allow(dead_code)]
fn _assert_risk(_: risk::Decision, _: Uuid) {}

//! Transfer requests: validation, idempotency, wallet preflight, and review.

use std::sync::Arc;

use uuid::Uuid;

use micro_payments_rs::platform::{
    errors::{AppError, Validation},
    idempotency, request_context,
};

use crate::{
    dao::CreateTransferParams,
    domain::{
        model::{Transfer, Verdict, rejection_reason, transfer_not_found},
        store::Store,
        wallet::WalletInfo,
    },
};

/// The most one transfer can move, in minor units: the wallet's limit, a
/// million dollars.
pub const MAX_AMOUNT: i64 = 100_000_000;

/// What a caller asks to transfer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreateTransfer {
    pub from: String,
    pub to: String,
    pub amount: i64,
    pub currency: String,
}

/// Handles the transfer API's requests.
#[derive(Clone)]
pub struct Service {
    store: Store,
    wallet: Option<Arc<dyn WalletInfo>>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Service {
    pub fn new(store: Store, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            store,
            wallet: None,
            wake,
        }
    }

    /// Makes the service preflight wallets before creating a transfer.
    pub fn with_wallet(mut self, wallet: Arc<dyn WalletInfo>) -> Self {
        self.wallet = Some(wallet);
        self
    }

    /// Starts a transfer, once per idempotency key. Returns whether this call
    /// created it.
    pub async fn create(
        &self,
        user_id: Uuid,
        idempotency_key: &str,
        request: CreateTransfer,
    ) -> Result<(Transfer, bool), AppError> {
        if idempotency_key.is_empty() || idempotency_key.len() > 255 {
            return Err(idempotency::key_required());
        }

        let mut validation = Validation::new();
        let from = Uuid::parse_str(&request.from).ok();
        if from.is_none() {
            validation.add("from", "must be a wallet ID");
        }
        let to = Uuid::parse_str(&request.to).ok();
        if to.is_none() {
            validation.add("to", "must be a wallet ID");
        } else if to == from {
            validation.add("to", "must be a different wallet");
        }
        if request.amount <= 0 {
            validation.add(
                "amount",
                "must be a positive number of minor units, like 1050 for 10.50",
            );
        } else if request.amount > MAX_AMOUNT {
            validation.add("amount", format!("must be at most {MAX_AMOUNT}"));
        }
        if !valid_currency(&request.currency) {
            validation.add("currency", "must be a three-letter ISO 4217 code, like USD");
        }
        if let Some(error) = validation.finish() {
            return Err(error);
        }
        let (Some(from), Some(to)) = (from, to) else {
            unreachable!("validation would have refused a missing wallet ID");
        };

        if let Some(existing) = self.store.get_by_key(user_id, idempotency_key).await? {
            if existing.from != from
                || existing.to != to
                || existing.amount != request.amount
                || existing.currency != request.currency
            {
                return Err(idempotency::key_reused());
            }
            return Ok((existing, true));
        }

        if let Some(wallet) = &self.wallet {
            let mut validation = Validation::new();
            validate_wallets(
                wallet.as_ref(),
                user_id,
                from,
                to,
                &request.currency,
                &mut validation,
            )
            .await?;
            if let Some(error) = validation.finish() {
                return Err(error);
            }
        }

        let (transfer, created) = self
            .store
            .create(CreateTransferParams {
                user_id,
                idempotency_key: idempotency_key.to_owned(),
                from_wallet_id: from,
                to_wallet_id: to,
                amount: request.amount,
                currency: request.currency.clone(),
                trace_context: request_context::trace_carrier(),
            })
            .await?;
        if !created
            && (transfer.from != from
                || transfer.to != to
                || transfer.amount != request.amount
                || transfer.currency != request.currency)
        {
            return Err(idempotency::key_reused());
        }
        if created {
            (self.wake)();
        }
        Ok((transfer, !created))
    }

    /// Returns one of `user_id`'s transfers.
    pub async fn get(&self, user_id: Uuid, id: Uuid) -> Result<Transfer, AppError> {
        let transfer = self.store.get(id).await?;
        if transfer.user_id != user_id {
            return Err(transfer_not_found());
        }
        Ok(transfer)
    }

    /// Records a reviewer's verdict on a transfer in review.
    pub async fn review(&self, id: Uuid, verdict: Verdict) -> Result<Transfer, AppError> {
        let transfer = self.store.get(id).await?;
        let moved = self.store.review(&transfer, verdict).await?;
        (self.wake)();
        Ok(moved)
    }
}

fn valid_currency(currency: &str) -> bool {
    currency.len() == 3 && currency.bytes().all(|byte| byte.is_ascii_uppercase())
}

/// Rejects wallets that cannot participate in the transfer: missing, frozen,
/// in another currency, or not owned by the caller.
async fn validate_wallets(
    wallet: &dyn WalletInfo,
    user: Uuid,
    from: Uuid,
    to: Uuid,
    currency: &str,
    validation: &mut Validation,
) -> Result<(), AppError> {
    match wallet.describe_wallet(from).await {
        Ok(details) => {
            if details.owner_id != user {
                validation.add("from", "no such wallet");
            } else if details.currency != currency {
                validation.add(
                    "currency",
                    format!(
                        "must match the from wallet's currency, {}",
                        details.currency
                    ),
                );
            } else if details.frozen {
                validation.add("from", "wallet is frozen");
            }
        }
        Err(error) if rejection_reason(&error) == Some("wallet_not_found") => {
            validation.add("from", "no such wallet");
        }
        Err(error) => return Err(error.context("describe from wallet")),
    }

    match wallet.describe_wallet(to).await {
        Ok(details) => {
            if details.currency != currency {
                validation.add("to", format!("must be a {currency} wallet"));
            } else if details.frozen {
                validation.add("to", "wallet is frozen");
            }
        }
        Err(error) if rejection_reason(&error) == Some("wallet_not_found") => {
            validation.add("to", "no such wallet");
        }
        Err(error) => return Err(error.context("describe to wallet")),
    }
    Ok(())
}

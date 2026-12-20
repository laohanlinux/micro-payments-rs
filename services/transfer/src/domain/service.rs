//! Transfer requests: validation, idempotency, wallet preflight, and review.

use std::{collections::HashMap, sync::Arc};

use chrono::{DateTime, Utc};
use uuid::Uuid;

use payments_shared::platform::{
    errors::{AppError, Validation},
    idempotency, request_context,
};

use crate::{
    dao::CreateTransferParams,
    domain::{
        audit,
        model::{
            DecisionRecord, ReviewQueue, ReviewTransfer, StepRecord, Transfer, TransferDetail,
            Verdict, rejection_reason, transfer_not_found,
        },
        pagination,
        state::State,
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

    /// Lists transfers waiting for review, oldest waiting first.
    pub async fn list_review(
        &self,
        cursor: Option<&str>,
        limit: i64,
    ) -> Result<ReviewQueue, AppError> {
        let limit = pagination::page_limit(limit)?;
        let after = match cursor.map(str::trim).filter(|value| !value.is_empty()) {
            Some(value) => Some(pagination::decode(value)?),
            None => None,
        };
        let mut rows = self.store.list_review(after, limit + 1).await?;
        let has_more = rows.len() as i64 > limit;
        if has_more {
            rows.truncate(limit as usize);
        }
        let next_cursor = has_more
            .then(|| {
                rows.last()
                    .map(|transfer| pagination::encode(transfer.updated_at, transfer.id))
            })
            .flatten();
        let ids: Vec<Uuid> = rows.iter().map(|transfer| transfer.id).collect();
        let decisions = self.store.latest_review_decisions(&ids).await?;
        let mut reasons: HashMap<Uuid, (Vec<String>, DateTime<Utc>)> = decisions
            .into_iter()
            .map(|decision| {
                (
                    decision.transfer_id,
                    (decision.reasons, decision.created_at),
                )
            })
            .collect();
        let transfers = rows
            .into_iter()
            .map(|transfer| {
                let (risk_reasons, review_requested_at) = reasons
                    .remove(&transfer.id)
                    .unwrap_or_else(|| (Vec::new(), transfer.updated_at));
                ReviewTransfer {
                    transfer,
                    risk_reasons,
                    review_requested_at,
                }
            })
            .collect();
        Ok(ReviewQueue {
            transfers,
            next_cursor,
        })
    }

    /// Lists transfers newest first, optionally filtered by state and user.
    pub async fn list_transfers(
        &self,
        state: Option<State>,
        user_id: Option<Uuid>,
        cursor: Option<&str>,
        limit: i64,
    ) -> Result<ReviewQueue, AppError> {
        let limit = pagination::page_limit(limit)?;
        let after = match cursor.map(str::trim).filter(|value| !value.is_empty()) {
            Some(value) => Some(pagination::decode(value)?),
            None => None,
        };
        let mut rows = self
            .store
            .list_transfers(state.map(State::as_str), user_id, after, limit + 1)
            .await?;
        let has_more = rows.len() as i64 > limit;
        if has_more {
            rows.truncate(limit as usize);
        }
        let next_cursor = has_more
            .then(|| {
                rows.last()
                    .map(|transfer| pagination::encode(transfer.created_at, transfer.id))
            })
            .flatten();
        let ids: Vec<Uuid> = rows.iter().map(|transfer| transfer.id).collect();
        let decisions = self.store.latest_review_decisions(&ids).await?;
        let mut reasons: HashMap<Uuid, (Vec<String>, DateTime<Utc>)> = decisions
            .into_iter()
            .map(|decision| {
                (
                    decision.transfer_id,
                    (decision.reasons, decision.created_at),
                )
            })
            .collect();
        let transfers = rows
            .into_iter()
            .map(|transfer| {
                let (risk_reasons, review_requested_at) = reasons
                    .remove(&transfer.id)
                    .unwrap_or_else(|| (Vec::new(), transfer.updated_at));
                ReviewTransfer {
                    transfer,
                    risk_reasons,
                    review_requested_at,
                }
            })
            .collect();
        Ok(ReviewQueue {
            transfers,
            next_cursor,
        })
    }

    /// Records a reviewer's verdict on a transfer in review.
    pub async fn review(&self, id: Uuid, verdict: Verdict) -> Result<Transfer, AppError> {
        let transfer = self.store.get(id).await?;
        let moved = self.store.review(&transfer, verdict).await?;
        (self.wake)();
        Ok(moved)
    }

    /// Returns a transfer with its review context, risk decisions, and saga steps.
    pub async fn detail(&self, id: Uuid) -> Result<TransferDetail, AppError> {
        let transfer = self.store.get(id).await?;
        let decisions = self.store.risk_decisions(id).await?;
        let steps = self.store.steps(id).await?;
        let latest_review = decisions
            .iter()
            .rev()
            .find(|decision| decision.decision == "review");
        let (risk_reasons, review_requested_at) = match latest_review {
            Some(decision) => (decision.reasons.clone(), decision.created_at),
            None => (Vec::new(), transfer.updated_at),
        };
        Ok(TransferDetail {
            transfer,
            risk_reasons,
            review_requested_at,
            risk_decisions: decisions
                .into_iter()
                .map(|decision| DecisionRecord {
                    decision: decision.decision,
                    reasons: decision.reasons,
                    decided_by: decision.decided_by,
                    note: decision.note,
                    created_at: decision.created_at,
                })
                .collect(),
            steps: steps
                .into_iter()
                .map(|step| StepRecord {
                    step: step.step,
                    outcome: step.outcome,
                    detail: step.detail,
                    created_at: step.created_at,
                })
                .collect(),
        })
    }

    /// Lists recorded sensitive actions, newest first, with an opaque keyset cursor.
    pub async fn list_audit(
        &self,
        filter: audit::Filter,
        cursor: Option<&str>,
        limit: i64,
    ) -> Result<audit::Page, AppError> {
        let query = filter.query.trim().to_owned();
        let action = filter.action.trim().to_owned();
        let from = filter.from;
        let to = filter.to;
        let mut validation = Validation::new();
        if query.chars().count() > 254 {
            validation.add("query", "must be at most 254 characters");
        }
        if action.chars().count() > 128 {
            validation.add("action", "must be at most 128 characters");
        }
        if let (Some(from), Some(to)) = (from, to)
            && from > to
        {
            validation.add("to", "must be at or after from");
        }
        if let Some(error) = validation.finish() {
            return Err(error);
        }
        let limit = pagination::page_limit(limit)?;
        let after = match cursor.map(str::trim).filter(|value| !value.is_empty()) {
            Some(value) => Some(audit::decode(value)?),
            None => None,
        };
        let filter = audit::Filter {
            query,
            action,
            from,
            to,
        };
        let mut rows = self.store.list_audit(&filter, after, limit + 1).await?;
        let has_more = rows.len() as i64 > limit;
        if has_more {
            rows.truncate(limit as usize);
        }
        let next_cursor = has_more
            .then(|| rows.last().map(|row| audit::encode(row.at, row.id)))
            .flatten();
        Ok(audit::Page {
            entries: rows
                .into_iter()
                .map(|row| audit::Entry {
                    id: row.id,
                    at: row.at,
                    actor: row.actor,
                    action: row.action,
                    target: row.target,
                    details: row.details,
                    client: row.client,
                    request_id: row.request_id,
                    trace_id: row.trace_id,
                })
                .collect(),
            next_cursor,
        })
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

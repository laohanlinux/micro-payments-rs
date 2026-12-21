//! A transfer and its saga history.

use chrono::{DateTime, Utc};
use serde_json::Value;
use uuid::Uuid;

use payments_shared::platform::errors::{AppError, ErrorCode};

use crate::{dao::TransferRow, domain::state::State};

/// Money moving between two wallets, and where it is in its saga.
#[derive(Clone, Debug)]
pub struct Transfer {
    pub id: Uuid,
    pub user_id: Uuid,
    pub from: Uuid,
    pub to: Uuid,
    pub amount: i64,
    pub currency: String,
    pub state: State,
    pub failure_reason: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub attempts: i32,
    pub version: i32,
    pub trace_context: Value,
}

impl Transfer {
    pub fn from_row(row: TransferRow) -> Result<Self, AppError> {
        let state = State::parse(&row.state).ok_or_else(|| {
            AppError::internal(std::io::Error::other(format!(
                "transfer {} has unknown state {:?}",
                row.id, row.state
            )))
        })?;
        Ok(Self {
            id: row.id,
            user_id: row.user_id,
            from: row.from_wallet_id,
            to: row.to_wallet_id,
            amount: row.amount,
            currency: row.currency,
            state,
            failure_reason: row.failure_reason,
            created_at: row.created_at,
            updated_at: row.updated_at,
            attempts: row.attempts,
            version: row.version,
            trace_context: row.trace_context,
        })
    }
}

/// A transfer waiting for human review, with the risk engine's reasons.
#[derive(Clone, Debug)]
pub struct ReviewTransfer {
    pub transfer: Transfer,
    pub risk_reasons: Vec<String>,
    pub review_requested_at: DateTime<Utc>,
}

/// One page of the human review queue.
#[derive(Clone, Debug)]
pub struct ReviewQueue {
    pub transfers: Vec<ReviewTransfer>,
    pub next_cursor: Option<String>,
}

/// One risk decision recorded for a transfer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecisionRecord {
    pub decision: String,
    pub reasons: Vec<String>,
    pub decided_by: String,
    pub note: String,
    pub created_at: DateTime<Utc>,
}

/// One try of a saga step, ordered with the other steps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepRecord {
    pub step: String,
    pub outcome: String,
    pub detail: String,
    pub created_at: DateTime<Utc>,
}

/// A transfer with its review context, risk decisions, and saga steps.
#[derive(Clone, Debug)]
pub struct TransferDetail {
    pub transfer: Transfer,
    pub risk_reasons: Vec<String>,
    pub review_requested_at: DateTime<Utc>,
    pub risk_decisions: Vec<DecisionRecord>,
    pub steps: Vec<StepRecord>,
}

/// One try of a saga step, for the history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    /// hold, capture or release.
    pub name: String,
    /// succeeded, rejected or failed.
    pub outcome: String,
    /// Why it was rejected, or the error.
    pub detail: String,
}

impl Step {
    pub fn new(
        name: impl Into<String>,
        outcome: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            outcome: outcome.into(),
            detail: detail.into(),
        }
    }
}

/// A person's decision on a transfer in review.
#[derive(Clone, Debug)]
pub struct Verdict {
    pub approve: bool,
    pub reviewer: String,
    /// Why, for whoever reads it next.
    pub note: String,
}

pub fn transfer_not_found() -> AppError {
    AppError::not_found_message("transfer not found")
}

pub fn not_in_review() -> AppError {
    AppError::conflict().detail("transfer is not in review")
}

/// Someone else changed the transfer since we read it.
pub fn stale() -> AppError {
    AppError::from(ErrorCode::Stale)
}

pub fn is_stale(error: &AppError) -> bool {
    error.error_code() == ErrorCode::Stale
}

/// A step the wallet refused for good, like insufficient funds.
pub fn rejection(reason: impl Into<String>) -> AppError {
    AppError::new(ErrorCode::Rejected, reason)
}

pub fn rejection_reason(error: &AppError) -> Option<&str> {
    (error.error_code() == ErrorCode::Rejected).then(|| error.message())
}

//! A transfer and its saga history.

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use crate::{db::transfer as dbt, platform::errors::AppError, transfer::state::State};

/// Money moving between two wallets, and where it's at.
#[derive(Clone, Debug, Serialize)]
pub struct Transfer {
    pub id: Uuid,
    #[serde(skip_serializing)]
    pub user_id: Uuid,
    #[serde(rename = "from")]
    pub from: Uuid,
    #[serde(rename = "to")]
    pub to: Uuid,
    pub amount: i64,
    pub currency: String,
    pub state: State,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub failure_reason: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[serde(skip_serializing)]
    pub attempts: i32,
    #[serde(skip_serializing)]
    pub version: i32,
    #[serde(skip_serializing)]
    pub trace_context: Value,
}

impl Transfer {
    pub fn from_row(row: dbt::Transfer) -> Result<Self, AppError> {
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
    AppError::rule("stale", "transfer changed since it was read")
}

pub fn is_stale(error: &AppError) -> bool {
    error.code() == "stale"
}

/// A step the wallet refused for good, like insufficient funds.
pub fn rejection(reason: impl Into<String>) -> AppError {
    AppError::rule("rejected", reason)
}

pub fn rejection_reason(error: &AppError) -> Option<&str> {
    (error.code() == "rejected").then(|| error.message())
}

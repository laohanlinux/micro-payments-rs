//! Transfers, saga history, and risk decisions.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{FromRow, PgExecutor};
use uuid::Uuid;

const CREATE_TRANSFER: &str = r#"
INSERT INTO transfers (user_id, idempotency_key, from_wallet_id, to_wallet_id, amount, currency, trace_context)
VALUES ($1, $2, $3, $4, $5, $6, $7)
ON CONFLICT (user_id, idempotency_key) DO NOTHING
RETURNING *
"#;

const GET_TRANSFER: &str = r#"
SELECT * FROM transfers
WHERE id = $1
"#;

const GET_TRANSFER_BY_KEY: &str = r#"
SELECT * FROM transfers
WHERE user_id = $1 AND idempotency_key = $2
"#;

const CLAIM_TRANSFERS: &str = r#"
UPDATE transfers
SET next_attempt_at = $1, version = version + 1
WHERE id IN (
    SELECT id FROM transfers
    WHERE state IN ('pending', 'in_review', 'funds_held', 'compensating')
      AND next_attempt_at <= now()
    ORDER BY next_attempt_at
    LIMIT $2
    FOR UPDATE SKIP LOCKED
)
RETURNING *
"#;

const ADVANCE_TRANSFER: &str = r#"
UPDATE transfers
SET state = $1, failure_reason = $2, attempts = 0,
    next_attempt_at = now() + make_interval(secs => $3),
    version = version + 1, updated_at = now()
WHERE id = $4 AND state = $5 AND version = $6
RETURNING *
"#;

const RETRY_TRANSFER: &str = r#"
UPDATE transfers
SET attempts = attempts + 1, next_attempt_at = $1, version = version + 1, updated_at = now()
WHERE id = $2 AND version = $3
"#;

const INSERT_STEP: &str = r#"
INSERT INTO transfer_steps (transfer_id, step, outcome, detail)
VALUES ($1, $2, $3, $4)
"#;

const INSERT_DECISION: &str = r#"
INSERT INTO risk_decisions (transfer_id, decision, reasons, decided_by, note)
VALUES ($1, $2, coalesce($3::text[], '{}'), $4, $5)
"#;

const PAID_BEFORE: &str = r#"
SELECT EXISTS (
    SELECT 1 FROM transfers
    WHERE user_id = $1 AND to_wallet_id = $2 AND state = 'completed'
)
"#;

const LIST_REVIEW_TRANSFERS: &str = r#"
SELECT * FROM transfers
WHERE state = 'in_review'
ORDER BY updated_at ASC, id ASC
LIMIT $1
"#;

const LIST_REVIEW_TRANSFERS_AFTER: &str = r#"
SELECT * FROM transfers
WHERE state = 'in_review' AND (updated_at, id) > ($1, $2)
ORDER BY updated_at ASC, id ASC
LIMIT $3
"#;

const LIST_TRANSFERS: &str = r#"
SELECT * FROM transfers
WHERE ($1 = '' OR state = $1)
  AND ($2::uuid IS NULL OR user_id = $2)
ORDER BY created_at DESC, id DESC
LIMIT $3
"#;

const LIST_TRANSFERS_AFTER: &str = r#"
SELECT * FROM transfers
WHERE ($1 = '' OR state = $1)
  AND ($2::uuid IS NULL OR user_id = $2)
  AND (created_at, id) < ($3, $4)
ORDER BY created_at DESC, id DESC
LIMIT $5
"#;

const LATEST_REVIEW_DECISIONS: &str = r#"
SELECT DISTINCT ON (transfer_id) transfer_id, reasons, created_at
FROM risk_decisions
WHERE transfer_id = ANY($1) AND decision = 'review'
ORDER BY transfer_id, id DESC
"#;

const LIST_RISK_DECISIONS: &str = r#"
SELECT * FROM risk_decisions
WHERE transfer_id = $1
ORDER BY id ASC
"#;

const LIST_TRANSFER_STEPS: &str = r#"
SELECT * FROM transfer_steps
WHERE transfer_id = $1
ORDER BY id ASC
"#;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, FromRow)]
pub struct Transfer {
    pub id: Uuid,
    pub user_id: Uuid,
    pub idempotency_key: String,
    pub from_wallet_id: Uuid,
    pub to_wallet_id: Uuid,
    pub amount: i64,
    pub currency: String,
    pub state: String,
    pub failure_reason: String,
    pub attempts: i32,
    pub next_attempt_at: DateTime<Utc>,
    pub version: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub trace_context: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromRow)]
pub struct TransferStep {
    pub id: i64,
    pub transfer_id: Uuid,
    pub step: String,
    pub outcome: String,
    pub detail: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromRow)]
pub struct RiskDecision {
    pub id: i64,
    pub transfer_id: Uuid,
    pub decision: String,
    pub reasons: Vec<String>,
    pub decided_by: String,
    pub note: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, FromRow)]
pub struct AuditLog {
    pub id: i64,
    pub at: DateTime<Utc>,
    pub actor: String,
    pub action: String,
    pub target: String,
    pub details: Value,
    pub client: String,
    pub request_id: String,
    pub trace_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, FromRow)]
pub struct OutboxEvent {
    pub seq: i64,
    pub event_id: Uuid,
    pub subject: String,
    pub payload: Value,
    pub created_at: DateTime<Utc>,
    pub published_at: Option<DateTime<Utc>>,
    pub trace_context: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CreateTransferParams {
    pub user_id: Uuid,
    pub idempotency_key: String,
    pub from_wallet_id: Uuid,
    pub to_wallet_id: Uuid,
    pub amount: i64,
    pub currency: String,
    pub trace_context: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetTransferByKeyParams {
    pub user_id: Uuid,
    pub idempotency_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimTransfersParams {
    pub lease_until: DateTime<Utc>,
    pub batch_size: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdvanceTransferParams {
    pub next_state: String,
    pub failure_reason: String,
    pub wait_seconds: f64,
    pub id: Uuid,
    pub state: String,
    pub version: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetryTransferParams {
    pub retry_at: DateTime<Utc>,
    pub id: Uuid,
    pub version: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertStepParams {
    pub transfer_id: Uuid,
    pub step: String,
    pub outcome: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertDecisionParams {
    pub transfer_id: Uuid,
    pub decision: String,
    pub reasons: Vec<String>,
    pub decided_by: String,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaidBeforeParams {
    pub user_id: Uuid,
    pub to_wallet_id: Uuid,
}

pub async fn create_transfer<'e, E>(
    executor: E,
    params: CreateTransferParams,
) -> sqlx::Result<Option<Transfer>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, Transfer>(CREATE_TRANSFER)
        .bind(params.user_id)
        .bind(params.idempotency_key)
        .bind(params.from_wallet_id)
        .bind(params.to_wallet_id)
        .bind(params.amount)
        .bind(params.currency)
        .bind(params.trace_context)
        .fetch_optional(executor)
        .await
}

pub async fn get_transfer<'e, E>(executor: E, id: Uuid) -> sqlx::Result<Option<Transfer>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, Transfer>(GET_TRANSFER)
        .bind(id)
        .fetch_optional(executor)
        .await
}

pub async fn get_transfer_by_key<'e, E>(
    executor: E,
    params: GetTransferByKeyParams,
) -> sqlx::Result<Option<Transfer>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, Transfer>(GET_TRANSFER_BY_KEY)
        .bind(params.user_id)
        .bind(params.idempotency_key)
        .fetch_optional(executor)
        .await
}

pub async fn claim_transfers<'e, E>(
    executor: E,
    params: ClaimTransfersParams,
) -> sqlx::Result<Vec<Transfer>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, Transfer>(CLAIM_TRANSFERS)
        .bind(params.lease_until)
        .bind(params.batch_size)
        .fetch_all(executor)
        .await
}

pub async fn advance_transfer<'e, E>(
    executor: E,
    params: AdvanceTransferParams,
) -> sqlx::Result<Option<Transfer>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, Transfer>(ADVANCE_TRANSFER)
        .bind(params.next_state)
        .bind(params.failure_reason)
        .bind(params.wait_seconds)
        .bind(params.id)
        .bind(params.state)
        .bind(params.version)
        .fetch_optional(executor)
        .await
}

pub async fn retry_transfer<'e, E>(executor: E, params: RetryTransferParams) -> sqlx::Result<u64>
where
    E: PgExecutor<'e>,
{
    let result = sqlx::query(RETRY_TRANSFER)
        .bind(params.retry_at)
        .bind(params.id)
        .bind(params.version)
        .execute(executor)
        .await?;
    Ok(result.rows_affected())
}

pub async fn insert_step<'e, E>(executor: E, params: InsertStepParams) -> sqlx::Result<()>
where
    E: PgExecutor<'e>,
{
    sqlx::query(INSERT_STEP)
        .bind(params.transfer_id)
        .bind(params.step)
        .bind(params.outcome)
        .bind(params.detail)
        .execute(executor)
        .await?;
    Ok(())
}

pub async fn insert_decision<'e, E>(executor: E, params: InsertDecisionParams) -> sqlx::Result<()>
where
    E: PgExecutor<'e>,
{
    sqlx::query(INSERT_DECISION)
        .bind(params.transfer_id)
        .bind(params.decision)
        .bind(params.reasons)
        .bind(params.decided_by)
        .bind(params.note)
        .execute(executor)
        .await?;
    Ok(())
}

pub async fn paid_before<'e, E>(executor: E, params: PaidBeforeParams) -> sqlx::Result<bool>
where
    E: PgExecutor<'e>,
{
    sqlx::query_scalar(PAID_BEFORE)
        .bind(params.user_id)
        .bind(params.to_wallet_id)
        .fetch_one(executor)
        .await
}

#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct ReviewReason {
    pub transfer_id: Uuid,
    pub reasons: Vec<String>,
    pub created_at: DateTime<Utc>,
}

pub async fn list_review_transfers<'e, E>(
    executor: E,
    after: Option<(DateTime<Utc>, Uuid)>,
    limit: i64,
) -> sqlx::Result<Vec<Transfer>>
where
    E: PgExecutor<'e>,
{
    match after {
        Some((updated_at, id)) => {
            sqlx::query_as::<_, Transfer>(LIST_REVIEW_TRANSFERS_AFTER)
                .bind(updated_at)
                .bind(id)
                .bind(limit)
                .fetch_all(executor)
                .await
        }
        None => {
            sqlx::query_as::<_, Transfer>(LIST_REVIEW_TRANSFERS)
                .bind(limit)
                .fetch_all(executor)
                .await
        }
    }
}

pub async fn latest_review_decisions<'e, E>(
    executor: E,
    transfer_ids: &[Uuid],
) -> sqlx::Result<Vec<ReviewReason>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, ReviewReason>(LATEST_REVIEW_DECISIONS)
        .bind(transfer_ids)
        .fetch_all(executor)
        .await
}

pub async fn list_transfers<'e, E>(
    executor: E,
    state: &str,
    user_id: Option<Uuid>,
    after: Option<(DateTime<Utc>, Uuid)>,
    limit: i64,
) -> sqlx::Result<Vec<Transfer>>
where
    E: PgExecutor<'e>,
{
    match after {
        Some((created_at, id)) => {
            sqlx::query_as::<_, Transfer>(LIST_TRANSFERS_AFTER)
                .bind(state)
                .bind(user_id)
                .bind(created_at)
                .bind(id)
                .bind(limit)
                .fetch_all(executor)
                .await
        }
        None => {
            sqlx::query_as::<_, Transfer>(LIST_TRANSFERS)
                .bind(state)
                .bind(user_id)
                .bind(limit)
                .fetch_all(executor)
                .await
        }
    }
}

pub async fn list_risk_decisions<'e, E>(
    executor: E,
    transfer_id: Uuid,
) -> sqlx::Result<Vec<RiskDecision>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, RiskDecision>(LIST_RISK_DECISIONS)
        .bind(transfer_id)
        .fetch_all(executor)
        .await
}

pub async fn list_transfer_steps<'e, E>(
    executor: E,
    transfer_id: Uuid,
) -> sqlx::Result<Vec<TransferStep>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, TransferStep>(LIST_TRANSFER_STEPS)
        .bind(transfer_id)
        .fetch_all(executor)
        .await
}

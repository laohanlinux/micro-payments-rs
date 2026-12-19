//! FX quotes: priced for a short time, then converted once.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgExecutor};
use uuid::Uuid;

const CREATE_QUOTE: &str = r#"
INSERT INTO fx_quotes (id, owner_id, sell_currency, sell_amount, buy_currency,
                       buy_amount, fee, rate, expires_at)
VALUES ($1, $2, $3, $4, $5, $6, $7, $8, now() + make_interval(secs => $9))
RETURNING *
"#;

const LOCK_QUOTE: &str = r#"
SELECT *, expires_at <= now() AS expired FROM fx_quotes
WHERE id = $1 AND owner_id = $2
FOR UPDATE
"#;

const USE_QUOTE: &str = r#"
UPDATE fx_quotes SET transaction_id = $2
WHERE id = $1
RETURNING *
"#;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromRow)]
pub struct FxQuote {
    pub id: Uuid,
    pub owner_id: Uuid,
    pub sell_currency: String,
    pub sell_amount: i64,
    pub buy_currency: String,
    pub buy_amount: i64,
    pub fee: i64,
    /// Exact rate in ten-billionths.
    pub rate: i64,
    pub expires_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub transaction_id: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromRow)]
pub struct LockQuoteRow {
    pub id: Uuid,
    pub owner_id: Uuid,
    pub sell_currency: String,
    pub sell_amount: i64,
    pub buy_currency: String,
    pub buy_amount: i64,
    pub fee: i64,
    pub rate: i64,
    pub expires_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub transaction_id: Option<Uuid>,
    pub expired: bool,
}

impl From<LockQuoteRow> for FxQuote {
    fn from(row: LockQuoteRow) -> Self {
        Self {
            id: row.id,
            owner_id: row.owner_id,
            sell_currency: row.sell_currency,
            sell_amount: row.sell_amount,
            buy_currency: row.buy_currency,
            buy_amount: row.buy_amount,
            fee: row.fee,
            rate: row.rate,
            expires_at: row.expires_at,
            created_at: row.created_at,
            transaction_id: row.transaction_id,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreateQuoteParams {
    pub id: Uuid,
    pub owner_id: Uuid,
    pub sell_currency: String,
    pub sell_amount: i64,
    pub buy_currency: String,
    pub buy_amount: i64,
    pub fee: i64,
    pub rate: i64,
    pub ttl_seconds: f64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockQuoteParams {
    pub id: Uuid,
    pub owner_id: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UseQuoteParams {
    pub id: Uuid,
    pub transaction_id: Option<Uuid>,
}

pub async fn create_quote<'e, E>(executor: E, params: CreateQuoteParams) -> sqlx::Result<FxQuote>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, FxQuote>(CREATE_QUOTE)
        .bind(params.id)
        .bind(params.owner_id)
        .bind(params.sell_currency)
        .bind(params.sell_amount)
        .bind(params.buy_currency)
        .bind(params.buy_amount)
        .bind(params.fee)
        .bind(params.rate)
        .bind(params.ttl_seconds)
        .fetch_one(executor)
        .await
}

pub async fn lock_quote<'e, E>(
    executor: E,
    params: LockQuoteParams,
) -> sqlx::Result<Option<LockQuoteRow>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, LockQuoteRow>(LOCK_QUOTE)
        .bind(params.id)
        .bind(params.owner_id)
        .fetch_optional(executor)
        .await
}

pub async fn use_quote<'e, E>(executor: E, params: UseQuoteParams) -> sqlx::Result<Option<FxQuote>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, FxQuote>(USE_QUOTE)
        .bind(params.id)
        .bind(params.transaction_id)
        .fetch_optional(executor)
        .await
}

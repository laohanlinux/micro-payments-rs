//! Holds: money set aside until it is captured or released.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgExecutor};
use uuid::Uuid;

const CREATE_HOLD: &str = r#"
INSERT INTO holds (id, wallet_id, amount, currency, hold_tx_id)
VALUES ($1, $2, $3, $4, $5)
RETURNING *
"#;

const GET_HOLD: &str = r#"
SELECT * FROM holds
WHERE id = $1
"#;

const LOCK_HOLD: &str = r#"
SELECT * FROM holds
WHERE id = $1
FOR UPDATE
"#;

const SETTLE_HOLD: &str = r#"
UPDATE holds
SET status = $2, settled_to = $3, settle_tx_id = $4, settled_at = now()
WHERE id = $1 AND status = 'held'
RETURNING *
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[sqlx(type_name = "hold_status", rename_all = "lowercase")]
#[serde(rename_all = "lowercase")]
pub enum HoldStatus {
    Held,
    Captured,
    Released,
}

impl HoldStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Held => "held",
            Self::Captured => "captured",
            Self::Released => "released",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromRow)]
pub struct Hold {
    pub id: Uuid,
    pub wallet_id: Uuid,
    pub amount: i64,
    pub currency: String,
    pub status: HoldStatus,
    pub hold_tx_id: Uuid,
    pub settled_to: Option<Uuid>,
    pub settle_tx_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub settled_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateHoldParams {
    pub id: Uuid,
    pub wallet_id: Uuid,
    pub amount: i64,
    pub currency: String,
    pub hold_tx_id: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettleHoldParams {
    pub id: Uuid,
    pub status: HoldStatus,
    pub settled_to: Option<Uuid>,
    pub settle_tx_id: Option<Uuid>,
}

pub async fn create_hold<'e, E>(executor: E, params: CreateHoldParams) -> sqlx::Result<Hold>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, Hold>(CREATE_HOLD)
        .bind(params.id)
        .bind(params.wallet_id)
        .bind(params.amount)
        .bind(params.currency)
        .bind(params.hold_tx_id)
        .fetch_one(executor)
        .await
}

pub async fn get_hold<'e, E>(executor: E, id: Uuid) -> sqlx::Result<Option<Hold>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, Hold>(GET_HOLD)
        .bind(id)
        .fetch_optional(executor)
        .await
}

pub async fn lock_hold<'e, E>(executor: E, id: Uuid) -> sqlx::Result<Option<Hold>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, Hold>(LOCK_HOLD)
        .bind(id)
        .fetch_optional(executor)
        .await
}

pub async fn settle_hold<'e, E>(executor: E, params: SettleHoldParams) -> sqlx::Result<Option<Hold>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, Hold>(SETTLE_HOLD)
        .bind(params.id)
        .bind(params.status)
        .bind(params.settled_to)
        .bind(params.settle_tx_id)
        .fetch_optional(executor)
        .await
}

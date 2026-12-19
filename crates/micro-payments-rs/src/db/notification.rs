//! Notification deduplication and dead letters.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgExecutor, PgPool};
use uuid::Uuid;

const INSERT_NOTIFICATION: &str = r#"
INSERT INTO notifications (event_id, user_id, recipient, subject)
VALUES ($1, $2, $3, $4)
ON CONFLICT (event_id) DO NOTHING
"#;

const INSERT_DEAD_LETTER: &str = r#"
INSERT INTO dead_letters (stream, seq, subject, payload, error, deliveries)
VALUES ($1, $2, $3, $4, $5, $6)
ON CONFLICT (stream, seq) DO NOTHING
"#;

const LIST_DEAD_LETTERS: &str = r#"
SELECT * FROM dead_letters
WHERE replayed_at IS NULL
ORDER BY failed_at
"#;

const MARK_REPLAYED: &str = r#"
UPDATE dead_letters SET replayed_at = now()
WHERE stream = $1 AND seq = $2
"#;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromRow)]
pub struct Notification {
    pub event_id: Uuid,
    pub user_id: Uuid,
    pub recipient: String,
    pub subject: String,
    pub status: String,
    pub locked_at: Option<DateTime<Utc>>,
    pub sent_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromRow)]
pub struct DeadLetter {
    pub stream: String,
    pub seq: i64,
    pub subject: String,
    pub payload: Vec<u8>,
    pub error: String,
    pub deliveries: i32,
    pub failed_at: DateTime<Utc>,
    pub replayed_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertNotificationParams {
    pub event_id: Uuid,
    pub user_id: Uuid,
    pub recipient: String,
    pub subject: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertDeadLetterParams {
    pub stream: String,
    pub seq: i64,
    pub subject: String,
    pub payload: Vec<u8>,
    pub error: String,
    pub deliveries: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkReplayedParams {
    pub stream: String,
    pub seq: i64,
}

pub async fn insert_notification<'e, E>(
    executor: E,
    params: InsertNotificationParams,
) -> sqlx::Result<u64>
where
    E: PgExecutor<'e>,
{
    let result = sqlx::query(INSERT_NOTIFICATION)
        .bind(params.event_id)
        .bind(params.user_id)
        .bind(params.recipient)
        .bind(params.subject)
        .execute(executor)
        .await?;
    Ok(result.rows_affected())
}

pub async fn insert_dead_letter<'e, E>(
    executor: E,
    params: InsertDeadLetterParams,
) -> sqlx::Result<()>
where
    E: PgExecutor<'e>,
{
    sqlx::query(INSERT_DEAD_LETTER)
        .bind(params.stream)
        .bind(params.seq)
        .bind(params.subject)
        .bind(params.payload)
        .bind(params.error)
        .bind(params.deliveries)
        .execute(executor)
        .await?;
    Ok(())
}

pub async fn list_dead_letters<'e, E>(executor: E) -> sqlx::Result<Vec<DeadLetter>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, DeadLetter>(LIST_DEAD_LETTERS)
        .fetch_all(executor)
        .await
}

pub async fn mark_replayed<'e, E>(executor: E, params: MarkReplayedParams) -> sqlx::Result<()>
where
    E: PgExecutor<'e>,
{
    sqlx::query(MARK_REPLAYED)
        .bind(params.stream)
        .bind(params.seq)
        .execute(executor)
        .await?;
    Ok(())
}

/// Pool-backed handle mirroring sqlc's `Queries` type.
#[derive(Clone, Debug)]
pub struct Queries {
    pool: PgPool,
}

impl Queries {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    pub async fn insert_notification(&self, params: InsertNotificationParams) -> sqlx::Result<u64> {
        insert_notification(&self.pool, params).await
    }

    pub async fn insert_dead_letter(&self, params: InsertDeadLetterParams) -> sqlx::Result<()> {
        insert_dead_letter(&self.pool, params).await
    }

    pub async fn list_dead_letters(&self) -> sqlx::Result<Vec<DeadLetter>> {
        list_dead_letters(&self.pool).await
    }

    pub async fn mark_replayed(&self, params: MarkReplayedParams) -> sqlx::Result<()> {
        mark_replayed(&self.pool, params).await
    }
}

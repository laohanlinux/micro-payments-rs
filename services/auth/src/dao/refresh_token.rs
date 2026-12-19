//! Refresh-token rows and queries.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgExecutor};
use uuid::Uuid;

const CREATE_REFRESH_TOKEN: &str = r#"
INSERT INTO refresh_tokens (user_id, token_hash, family_id, parent_id, expires_at)
VALUES ($1, $2, $3, $4, $5)
"#;

const GET_REFRESH_TOKEN_FOR_UPDATE: &str = r#"
SELECT * FROM refresh_tokens
WHERE token_hash = $1
FOR UPDATE
"#;

const ROTATE_REFRESH_TOKEN: &str = r#"
UPDATE refresh_tokens SET rotated_at = now()
WHERE id = $1
"#;

const REVOKE_FAMILY: &str = r#"
UPDATE refresh_tokens SET revoked_at = now()
WHERE family_id = $1 AND revoked_at IS NULL
"#;

const REVOKE_FAMILY_OF: &str = r#"
UPDATE refresh_tokens SET revoked_at = now()
WHERE revoked_at IS NULL
  AND family_id = (SELECT t.family_id FROM refresh_tokens t WHERE t.token_hash = $1)
"#;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromRow)]
pub struct RefreshTokenRecord {
    pub id: Uuid,
    pub user_id: Uuid,
    pub token_hash: Vec<u8>,
    pub family_id: Uuid,
    pub parent_id: Option<Uuid>,
    pub rotated_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub expires_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateRefreshTokenParams {
    pub user_id: Uuid,
    pub token_hash: Vec<u8>,
    pub family_id: Uuid,
    pub parent_id: Option<Uuid>,
    pub expires_at: DateTime<Utc>,
}

pub async fn create_refresh_token<'e, E>(
    executor: E,
    params: CreateRefreshTokenParams,
) -> sqlx::Result<()>
where
    E: PgExecutor<'e>,
{
    sqlx::query(CREATE_REFRESH_TOKEN)
        .bind(params.user_id)
        .bind(params.token_hash)
        .bind(params.family_id)
        .bind(params.parent_id)
        .bind(params.expires_at)
        .execute(executor)
        .await?;
    Ok(())
}

pub async fn get_refresh_token_for_update<'e, E>(
    executor: E,
    token_hash: &[u8],
) -> sqlx::Result<Option<RefreshTokenRecord>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, RefreshTokenRecord>(GET_REFRESH_TOKEN_FOR_UPDATE)
        .bind(token_hash)
        .fetch_optional(executor)
        .await
}

pub async fn rotate_refresh_token<'e, E>(executor: E, id: Uuid) -> sqlx::Result<()>
where
    E: PgExecutor<'e>,
{
    sqlx::query(ROTATE_REFRESH_TOKEN)
        .bind(id)
        .execute(executor)
        .await?;
    Ok(())
}

pub async fn revoke_family<'e, E>(executor: E, family_id: Uuid) -> sqlx::Result<u64>
where
    E: PgExecutor<'e>,
{
    let result = sqlx::query(REVOKE_FAMILY)
        .bind(family_id)
        .execute(executor)
        .await?;
    Ok(result.rows_affected())
}

pub async fn revoke_family_of<'e, E>(executor: E, token_hash: &[u8]) -> sqlx::Result<u64>
where
    E: PgExecutor<'e>,
{
    let result = sqlx::query(REVOKE_FAMILY_OF)
        .bind(token_hash)
        .execute(executor)
        .await?;
    Ok(result.rows_affected())
}

//! User rows and queries.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgExecutor};
use uuid::Uuid;

const CREATE_USER: &str = r#"
INSERT INTO users (email, password_hash)
VALUES ($1, $2)
RETURNING *
"#;

const GET_USER: &str = r#"
SELECT * FROM users
WHERE id = $1
"#;

const GET_USER_BY_EMAIL: &str = r#"
SELECT * FROM users
WHERE email = $1::citext
"#;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromRow)]
pub struct UserRecord {
    pub id: Uuid,
    pub email: String,
    pub password_hash: String,
    pub created_at: DateTime<Utc>,
    pub roles: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateUserParams {
    pub email: String,
    pub password_hash: String,
}

pub async fn create_user<'e, E>(executor: E, params: CreateUserParams) -> sqlx::Result<UserRecord>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, UserRecord>(CREATE_USER)
        .bind(params.email)
        .bind(params.password_hash)
        .fetch_one(executor)
        .await
}

pub async fn get_user<'e, E>(executor: E, id: Uuid) -> sqlx::Result<Option<UserRecord>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, UserRecord>(GET_USER)
        .bind(id)
        .fetch_optional(executor)
        .await
}

pub async fn get_user_by_email<'e, E>(executor: E, email: &str) -> sqlx::Result<Option<UserRecord>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, UserRecord>(GET_USER_BY_EMAIL)
        .bind(email)
        .fetch_optional(executor)
        .await
}

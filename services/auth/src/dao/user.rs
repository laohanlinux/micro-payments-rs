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

const GET_USER_FOR_UPDATE: &str = r#"
SELECT * FROM users
WHERE id = $1
FOR UPDATE
"#;

const UPDATE_USER_ROLES: &str = r#"
UPDATE users
SET roles = $2
WHERE id = $1
RETURNING *
"#;

const LIST_USERS: &str = r#"
SELECT * FROM users
WHERE ($1 = '' OR position(lower($1) in lower(email::text)) > 0)
  AND ($2::text = ''
       OR ($2::text = 'none' AND cardinality(roles) = 0)
       OR $2::text = ANY(roles))
ORDER BY created_at DESC, id DESC
LIMIT $3
"#;

const LIST_USERS_AFTER: &str = r#"
SELECT * FROM users
WHERE ($1 = '' OR position(lower($1) in lower(email::text)) > 0)
  AND ($2::text = ''
       OR ($2::text = 'none' AND cardinality(roles) = 0)
       OR $2::text = ANY(roles))
  AND (created_at, id) < ($3, $4)
ORDER BY created_at DESC, id DESC
LIMIT $5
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
pub struct ListUsersParams {
    pub query: String,
    pub role: String,
    pub after: Option<(DateTime<Utc>, Uuid)>,
    pub limit: i64,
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

pub async fn get_user_for_update<'e, E>(executor: E, id: Uuid) -> sqlx::Result<Option<UserRecord>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, UserRecord>(GET_USER_FOR_UPDATE)
        .bind(id)
        .fetch_optional(executor)
        .await
}

pub async fn update_user_roles<'e, E>(
    executor: E,
    id: Uuid,
    roles: &[String],
) -> sqlx::Result<Option<UserRecord>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, UserRecord>(UPDATE_USER_ROLES)
        .bind(id)
        .bind(roles)
        .fetch_optional(executor)
        .await
}

pub async fn list_users<'e, E>(
    executor: E,
    params: ListUsersParams,
) -> sqlx::Result<Vec<UserRecord>>
where
    E: PgExecutor<'e>,
{
    match params.after {
        Some((created_at, id)) => {
            sqlx::query_as::<_, UserRecord>(LIST_USERS_AFTER)
                .bind(params.query)
                .bind(params.role)
                .bind(created_at)
                .bind(id)
                .bind(params.limit)
                .fetch_all(executor)
                .await
        }
        None => {
            sqlx::query_as::<_, UserRecord>(LIST_USERS)
                .bind(params.query)
                .bind(params.role)
                .bind(params.limit)
                .fetch_all(executor)
                .await
        }
    }
}

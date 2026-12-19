//! Webhook endpoints and their queries.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgExecutor};
use uuid::Uuid;

const CREATE_ENDPOINT: &str = r#"
INSERT INTO webhook_endpoints (id, user_id, url, event_types, secret)
VALUES ($1, $2, $3, $4, $5)
RETURNING *
"#;

const LIST_ENDPOINTS: &str = r#"
SELECT id, url, event_types, created_at FROM webhook_endpoints
WHERE user_id = $1
ORDER BY created_at
"#;

const DELETE_ENDPOINT: &str = r#"
DELETE FROM webhook_endpoints WHERE id = $1 AND user_id = $2
"#;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromRow)]
pub struct WebhookEndpoint {
    pub id: Uuid,
    pub user_id: Uuid,
    pub url: String,
    pub event_types: Vec<String>,
    pub secret: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromRow)]
pub struct EndpointSummary {
    pub id: Uuid,
    pub url: String,
    pub event_types: Vec<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateEndpointParams {
    pub id: Uuid,
    pub user_id: Uuid,
    pub url: String,
    pub event_types: Vec<String>,
    pub secret: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteEndpointParams {
    pub id: Uuid,
    pub user_id: Uuid,
}

pub async fn create_endpoint<'e, E>(
    executor: E,
    params: CreateEndpointParams,
) -> sqlx::Result<WebhookEndpoint>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, WebhookEndpoint>(CREATE_ENDPOINT)
        .bind(params.id)
        .bind(params.user_id)
        .bind(params.url)
        .bind(params.event_types)
        .bind(params.secret)
        .fetch_one(executor)
        .await
}

pub async fn list_endpoints<'e, E>(executor: E, user_id: Uuid) -> sqlx::Result<Vec<EndpointSummary>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, EndpointSummary>(LIST_ENDPOINTS)
        .bind(user_id)
        .fetch_all(executor)
        .await
}

pub async fn delete_endpoint<'e, E>(executor: E, params: DeleteEndpointParams) -> sqlx::Result<u64>
where
    E: PgExecutor<'e>,
{
    let result = sqlx::query(DELETE_ENDPOINT)
        .bind(params.id)
        .bind(params.user_id)
        .execute(executor)
        .await?;
    Ok(result.rows_affected())
}

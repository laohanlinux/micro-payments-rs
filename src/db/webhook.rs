//! Webhook endpoints, fan-out, delivery leases, and replay.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgExecutor, PgPool};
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

const FAN_OUT: &str = r#"
INSERT INTO webhook_deliveries (endpoint_id, event_id, event_type, payload)
SELECT id, $1::uuid, $2::text, $3::bytea FROM webhook_endpoints
WHERE user_id = $4 AND $2 = ANY (event_types)
ON CONFLICT (endpoint_id, event_id) DO NOTHING
"#;

const CLAIM_DUE: &str = r#"
UPDATE webhook_deliveries d SET next_attempt_at = now() + interval '1 minute'
FROM webhook_endpoints e
WHERE e.id = d.endpoint_id AND d.id IN (
    SELECT id FROM webhook_deliveries
    WHERE state = 'pending' AND next_attempt_at <= now()
    ORDER BY next_attempt_at
    LIMIT $1
    FOR UPDATE SKIP LOCKED
)
RETURNING d.id, d.event_id, d.payload, d.attempts, e.url, e.secret
"#;

const RECORD_ATTEMPT: &str = r#"
UPDATE webhook_deliveries
SET attempts = attempts + 1, state = $1,
    next_attempt_at = now() + make_interval(secs => $2),
    last_status = $3, last_error = $4, last_response_ms = $5
WHERE id = $6
"#;

const LIST_DELIVERIES: &str = r#"
SELECT d.id, d.event_id, d.event_type, d.state, d.attempts, d.last_status,
       d.last_error, d.last_response_ms, d.next_attempt_at, d.created_at
FROM webhook_deliveries d JOIN webhook_endpoints e ON e.id = d.endpoint_id
WHERE e.user_id = $1 AND d.endpoint_id = $2
ORDER BY d.created_at DESC
LIMIT 50
"#;

const REPLAY: &str = r#"
UPDATE webhook_deliveries d SET state = 'pending', attempts = 0, next_attempt_at = now()
FROM webhook_endpoints e
WHERE e.id = d.endpoint_id AND d.id = $1 AND e.user_id = $2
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
pub struct WebhookDelivery {
    pub id: Uuid,
    pub endpoint_id: Uuid,
    pub event_id: Uuid,
    pub event_type: String,
    pub payload: Vec<u8>,
    pub state: String,
    pub attempts: i32,
    pub next_attempt_at: DateTime<Utc>,
    pub last_status: i32,
    pub last_error: String,
    pub last_response_ms: i32,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromRow)]
pub struct EndpointSummary {
    pub id: Uuid,
    pub url: String,
    pub event_types: Vec<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromRow)]
pub struct ClaimedDelivery {
    pub id: Uuid,
    pub event_id: Uuid,
    pub payload: Vec<u8>,
    pub attempts: i32,
    pub url: String,
    pub secret: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromRow)]
pub struct DeliverySummary {
    pub id: Uuid,
    pub event_id: Uuid,
    pub event_type: String,
    pub state: String,
    pub attempts: i32,
    pub last_status: i32,
    pub last_error: String,
    pub last_response_ms: i32,
    pub next_attempt_at: DateTime<Utc>,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FanOutParams {
    pub event_id: Uuid,
    pub event_type: String,
    pub payload: Vec<u8>,
    pub user_id: Uuid,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecordAttemptParams {
    pub state: String,
    pub retry_in_seconds: f64,
    pub last_status: i32,
    pub last_error: String,
    pub last_response_ms: i32,
    pub id: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListDeliveriesParams {
    pub user_id: Uuid,
    pub endpoint_id: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayParams {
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

pub async fn fan_out<'e, E>(executor: E, params: FanOutParams) -> sqlx::Result<u64>
where
    E: PgExecutor<'e>,
{
    let result = sqlx::query(FAN_OUT)
        .bind(params.event_id)
        .bind(params.event_type)
        .bind(params.payload)
        .bind(params.user_id)
        .execute(executor)
        .await?;
    Ok(result.rows_affected())
}

pub async fn claim_due<'e, E>(executor: E, limit: i32) -> sqlx::Result<Vec<ClaimedDelivery>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, ClaimedDelivery>(CLAIM_DUE)
        .bind(limit)
        .fetch_all(executor)
        .await
}

pub async fn record_attempt<'e, E>(executor: E, params: RecordAttemptParams) -> sqlx::Result<()>
where
    E: PgExecutor<'e>,
{
    sqlx::query(RECORD_ATTEMPT)
        .bind(params.state)
        .bind(params.retry_in_seconds)
        .bind(params.last_status)
        .bind(params.last_error)
        .bind(params.last_response_ms)
        .bind(params.id)
        .execute(executor)
        .await?;
    Ok(())
}

pub async fn list_deliveries<'e, E>(
    executor: E,
    params: ListDeliveriesParams,
) -> sqlx::Result<Vec<DeliverySummary>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, DeliverySummary>(LIST_DELIVERIES)
        .bind(params.user_id)
        .bind(params.endpoint_id)
        .fetch_all(executor)
        .await
}

pub async fn replay<'e, E>(executor: E, params: ReplayParams) -> sqlx::Result<u64>
where
    E: PgExecutor<'e>,
{
    let result = sqlx::query(REPLAY)
        .bind(params.id)
        .bind(params.user_id)
        .execute(executor)
        .await?;
    Ok(result.rows_affected())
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

    pub async fn create_endpoint(
        &self,
        params: CreateEndpointParams,
    ) -> sqlx::Result<WebhookEndpoint> {
        create_endpoint(&self.pool, params).await
    }

    pub async fn list_endpoints(&self, user_id: Uuid) -> sqlx::Result<Vec<EndpointSummary>> {
        list_endpoints(&self.pool, user_id).await
    }

    pub async fn delete_endpoint(&self, params: DeleteEndpointParams) -> sqlx::Result<u64> {
        delete_endpoint(&self.pool, params).await
    }

    pub async fn fan_out(&self, params: FanOutParams) -> sqlx::Result<u64> {
        fan_out(&self.pool, params).await
    }

    pub async fn claim_due(&self, limit: i32) -> sqlx::Result<Vec<ClaimedDelivery>> {
        claim_due(&self.pool, limit).await
    }

    pub async fn record_attempt(&self, params: RecordAttemptParams) -> sqlx::Result<()> {
        record_attempt(&self.pool, params).await
    }

    pub async fn list_deliveries(
        &self,
        params: ListDeliveriesParams,
    ) -> sqlx::Result<Vec<DeliverySummary>> {
        list_deliveries(&self.pool, params).await
    }

    pub async fn replay(&self, params: ReplayParams) -> sqlx::Result<u64> {
        replay(&self.pool, params).await
    }
}

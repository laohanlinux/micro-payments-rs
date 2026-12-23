//! Safe retries: one request per idempotency key, and the first response
//! replayed, byte for byte, to every retry.

use std::{future::Future, time::Duration};

use axum::{body::Body, response::Response as HttpResponse};
use chrono::{DateTime, Utc};
use http::{StatusCode, header::CONTENT_TYPE};
use rand::Rng as _;
use redis::aio::ConnectionManager;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Row, postgres::PgRow, postgres::Postgres};

use crate::platform::{
    errors::{AppError, ErrorCode},
    postgres::{self, Retryable as _},
};

pub const KEY_HEADER: &str = "Idempotency-Key";
pub const REPLAYED_HEADER: &str = "Idempotent-Replayed";
const TTL_SECONDS: i64 = 24 * 60 * 60;
/// A claim older than this was abandoned by a request that died.
const LEASE_SECONDS: i64 = 60;
/// How long Redis keeps a completed response. Older retries are answered by
/// Postgres.
const CACHE_TTL_SECONDS: i64 = 60 * 60;

pub fn key_required() -> AppError {
    AppError::from(ErrorCode::IdempotencyKeyRequired)
}

pub fn key_reused() -> AppError {
    AppError::from(ErrorCode::IdempotencyKeyReused)
}

pub fn in_progress() -> AppError {
    AppError::from(ErrorCode::RequestInProgress)
}

/// One operation: the key a client sent, the caller that sent it, and a
/// fingerprint of the request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    pub scope: String,
    pub value: String,
    pub fingerprint: [u8; 32],
}

impl Key {
    pub fn new(scope: impl Into<String>, value: impl Into<String>, fingerprint: [u8; 32]) -> Self {
        Self {
            scope: scope.into(),
            value: value.into(),
            fingerprint,
        }
    }

    pub fn from_header(
        header: Option<&str>,
        scope: impl Into<String>,
        method: &str,
        path: &str,
        request: &impl Serialize,
    ) -> Result<Self, AppError> {
        let value = header.unwrap_or("");
        if value.is_empty() || value.len() > 255 {
            return Err(key_required());
        }
        Ok(Self {
            scope: scope.into(),
            value: value.to_owned(),
            fingerprint: fingerprint(method, path, request).map_err(AppError::internal)?,
        })
    }
}

/// SHA-256 of the method, the path and the canonical request body.
pub fn fingerprint(
    method: &str,
    path: &str,
    request: &impl Serialize,
) -> Result<[u8; 32], serde_json::Error> {
    Ok(fingerprint_bytes(
        method,
        path,
        &serde_json::to_vec(request)?,
    ))
}

/// A fingerprint over raw request bytes, for transports that do not use JSON.
pub fn fingerprint_bytes(transport: &str, method: &str, body: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(format!("{transport} {method}\n").as_bytes());
    hasher.update(body);
    hasher.finalize().into()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
    pub replayed: bool,
}

impl Response {
    pub fn json(status: u16, value: &impl Serialize) -> Result<Self, AppError> {
        let mut body = serde_json::to_vec(value).map_err(AppError::internal)?;
        body.push(b'\n');
        Ok(Self {
            status,
            body,
            replayed: false,
        })
    }

    pub fn into_http(self) -> HttpResponse {
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let mut builder = HttpResponse::builder()
            .status(status)
            .header(CONTENT_TYPE, "application/json");
        if self.replayed {
            builder = builder.header(REPLAYED_HEADER, "true");
        }
        builder
            .body(Body::from(self.body))
            .expect("a valid response")
    }
}

#[derive(Clone)]
pub struct Store {
    pool: PgPool,
    cache: Option<ConnectionManager>,
}

#[derive(Serialize, Deserialize)]
struct CachedResponse {
    fingerprint: Vec<u8>,
    status: u16,
    body: Vec<u8>,
}

fn cache_key(key: &Key) -> String {
    format!("idempotency:{}:{}", key.scope, key.value)
}

enum Claim {
    Claimed(DateTime<Utc>),
    Replayed(Response),
}

impl Store {
    pub fn new(pool: PgPool) -> Self {
        Self { pool, cache: None }
    }

    /// Keeps completed responses in Redis too, in front of Postgres.
    pub fn with_cache(pool: PgPool, cache: ConnectionManager) -> Self {
        Self {
            pool,
            cache: Some(cache),
        }
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Runs the work once per key. A retry with the same key and request gets
    /// the stored response back, and the work does not run again.
    pub async fn run<F>(&self, key: &Key, mut work: F) -> Result<Response, AppError>
    where
        F: AsyncFnMut(&mut sqlx::Transaction<'_, Postgres>) -> Result<Response, AppError>,
    {
        // The fast path: a retry of a request that completed recently.
        if let Some(response) = self.cached(key).await? {
            return Ok(response);
        }

        let token = match self.claim(key).await? {
            Claim::Replayed(response) => {
                self.remember(key, &response).await;
                return Ok(response);
            }
            Claim::Claimed(token) => token,
        };

        let mut backoff = Duration::from_millis(10);
        for attempt in 1..=postgres::MAX_ATTEMPTS {
            match self.attempt(key, &token, &mut work).await {
                Ok(response) => {
                    self.remember(key, &response).await;
                    return Ok(response);
                }
                Err(error) => {
                    if error.retryable() && attempt < postgres::MAX_ATTEMPTS {
                        let ceiling = backoff.as_millis().max(1) as u64;
                        let wait = rand::rng().random_range(0..ceiling);
                        tokio::time::sleep(Duration::from_millis(wait)).await;
                        backoff = backoff.saturating_mul(2);
                        continue;
                    }
                    self.release(key, &token).await;
                    return Err(error);
                }
            }
        }
        unreachable!("the final attempt returns")
    }

    /// Deletes expired keys. Call it on a timer.
    pub async fn cleanup_once(&self) -> Result<u64, AppError> {
        let deleted = sqlx::query("DELETE FROM idempotency_keys WHERE expires_at < now()")
            .execute(&self.pool)
            .await
            .map_err(AppError::internal)?;
        Ok(deleted.rows_affected())
    }

    /// Looks `key` up in Redis. When Redis does not know it, or is down,
    /// Postgres decides.
    async fn cached(&self, key: &Key) -> Result<Option<Response>, AppError> {
        let Some(cache) = &self.cache else {
            return Ok(None);
        };
        let mut client = cache.clone();
        let stored: redis::RedisResult<Option<Vec<u8>>> = redis::cmd("GET")
            .arg(cache_key(key))
            .query_async(&mut client)
            .await;
        let data = match stored {
            Ok(Some(data)) => data,
            Ok(None) => return Ok(None),
            Err(error) => {
                tracing::warn!(%error, "idempotency cache unavailable, using postgres");
                return Ok(None);
            }
        };
        let cached: CachedResponse = match serde_json::from_slice(&data) {
            Ok(cached) => cached,
            Err(error) => {
                tracing::warn!(%error, key = %cache_key(key), "idempotency cache: bad entry");
                return Ok(None);
            }
        };
        if cached.fingerprint.as_slice() != key.fingerprint {
            return Err(key_reused());
        }
        Ok(Some(Response {
            status: cached.status,
            body: cached.body,
            replayed: true,
        }))
    }

    /// Stores a completed response in Redis. If that fails, we only lose the
    /// fast path, so the error is logged, never returned.
    async fn remember(&self, key: &Key, response: &Response) {
        let Some(cache) = &self.cache else {
            return;
        };
        let data = match serde_json::to_vec(&CachedResponse {
            fingerprint: key.fingerprint.to_vec(),
            status: response.status,
            body: response.body.clone(),
        }) {
            Ok(data) => data,
            Err(error) => {
                tracing::warn!(%error, "idempotency cache: encode response");
                return;
            }
        };
        let mut client = cache.clone();
        let stored: redis::RedisResult<()> = redis::cmd("SET")
            .arg(cache_key(key))
            .arg(data)
            .arg("EX")
            .arg(CACHE_TTL_SECONDS)
            .query_async(&mut client)
            .await;
        if let Err(error) = stored {
            tracing::warn!(%error, "idempotency cache unavailable, response not cached");
        }
    }

    /// Deletes expired keys every `interval`, until `shutdown` completes.
    pub async fn cleanup_loop<F: Future<Output = ()>>(&self, interval: Duration, shutdown: F) {
        let mut ticker = tokio::time::interval(interval);
        ticker.tick().await;
        tokio::pin!(shutdown);
        loop {
            tokio::select! {
                _ = &mut shutdown => break,
                _ = ticker.tick() => match self.cleanup_once().await {
                    Ok(0) => {}
                    Ok(count) => tracing::info!(count, "deleted expired idempotency keys"),
                    Err(error) => tracing::warn!(%error, "delete expired idempotency keys"),
                }
            }
        }
    }

    async fn claim(&self, key: &Key) -> Result<Claim, AppError> {
        let mut transaction = self.pool.begin().await.map_err(AppError::internal)?;
        let inserted: Option<DateTime<Utc>> = sqlx::query_scalar(
            r#"
            INSERT INTO idempotency_keys (scope, key, fingerprint, expires_at)
            VALUES ($1, $2, $3, now() + make_interval(secs => $4))
            ON CONFLICT (scope, key) DO NOTHING
            RETURNING locked_at
            "#,
        )
        .bind(&key.scope)
        .bind(&key.value)
        .bind(key.fingerprint.as_slice())
        .bind(TTL_SECONDS)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(AppError::internal)?;

        if let Some(token) = inserted {
            transaction.commit().await.map_err(AppError::internal)?;
            return Ok(Claim::Claimed(token));
        }

        match existing(&mut transaction, key).await? {
            Existing::Completed(response) => {
                transaction.commit().await.map_err(AppError::internal)?;
                Ok(Claim::Replayed(response))
            }
            Existing::Claimed(token) => {
                transaction.commit().await.map_err(AppError::internal)?;
                Ok(Claim::Claimed(token))
            }
            Existing::InProgress => Err(in_progress()),
        }
    }

    async fn attempt<F>(
        &self,
        key: &Key,
        token: &DateTime<Utc>,
        work: &mut F,
    ) -> Result<Response, AppError>
    where
        F: AsyncFnMut(&mut sqlx::Transaction<'_, Postgres>) -> Result<Response, AppError>,
    {
        let mut transaction = self.pool.begin().await.map_err(AppError::internal)?;
        let response = work(&mut transaction).await?;

        let completed = sqlx::query(
            r#"
            UPDATE idempotency_keys
            SET status = 'completed', response_code = $3, response_body = $4, completed_at = now()
            WHERE scope = $1 AND key = $2 AND status = 'in_progress' AND locked_at = $5
            "#,
        )
        .bind(&key.scope)
        .bind(&key.value)
        .bind(i32::from(response.status))
        .bind(response.body.as_slice())
        .bind(token)
        .execute(&mut *transaction)
        .await
        .map_err(AppError::internal)?;
        if completed.rows_affected() == 0 {
            return Err(in_progress());
        }

        transaction.commit().await.map_err(AppError::internal)?;
        Ok(response)
    }

    async fn release(&self, key: &Key, token: &DateTime<Utc>) {
        let released = tokio::time::timeout(
            Duration::from_secs(5),
            sqlx::query(
                "DELETE FROM idempotency_keys
                 WHERE scope = $1 AND key = $2 AND status = 'in_progress' AND locked_at = $3",
            )
            .bind(&key.scope)
            .bind(&key.value)
            .bind(token)
            .execute(&self.pool),
        )
        .await;
        match released {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => tracing::warn!(%error, "release idempotency key"),
            Err(_) => tracing::warn!("release idempotency key timed out"),
        }
    }
}

enum Existing {
    Completed(Response),
    Claimed(DateTime<Utc>),
    InProgress,
}

async fn existing(
    transaction: &mut sqlx::Transaction<'_, Postgres>,
    key: &Key,
) -> Result<Existing, AppError> {
    let row: Option<PgRow> = sqlx::query(
        r#"
        SELECT fingerprint, status, response_code, response_body,
               locked_at < now() - make_interval(secs => $3) AS abandoned
        FROM idempotency_keys
        WHERE scope = $1 AND key = $2
        FOR UPDATE
        "#,
    )
    .bind(&key.scope)
    .bind(&key.value)
    .bind(LEASE_SECONDS)
    .fetch_optional(&mut **transaction)
    .await
    .map_err(AppError::internal)?;

    let Some(row) = row else {
        // A request that failed released it a moment ago; a retry can claim it.
        return Err(in_progress());
    };

    let fingerprint: Vec<u8> = row.try_get("fingerprint").map_err(AppError::internal)?;
    if fingerprint.as_slice() != key.fingerprint {
        return Err(key_reused());
    }

    let status: String = row.try_get("status").map_err(AppError::internal)?;
    if status == "completed" {
        let code: Option<i32> = row.try_get("response_code").map_err(AppError::internal)?;
        let body: Option<Vec<u8>> = row.try_get("response_body").map_err(AppError::internal)?;
        return Ok(Existing::Completed(Response {
            status: code.unwrap_or(500) as u16,
            body: body.unwrap_or_default(),
            replayed: true,
        }));
    }

    let abandoned: bool = row.try_get("abandoned").map_err(AppError::internal)?;
    if !abandoned {
        return Ok(Existing::InProgress);
    }

    let locked_at: DateTime<Utc> = sqlx::query_scalar(
        "UPDATE idempotency_keys SET locked_at = now()
         WHERE scope = $1 AND key = $2
         RETURNING locked_at",
    )
    .bind(&key.scope)
    .bind(&key.value)
    .fetch_one(&mut **transaction)
    .await
    .map_err(AppError::internal)?;
    Ok(Existing::Claimed(locked_at))
}

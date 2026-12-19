//! PostgreSQL pool setup and transaction retries for serialization failures
//! and deadlocks.

use std::{future::Future, time::Duration};

use rand::Rng as _;
use sqlx::PgPool;

use crate::platform::errors::AppError;

/// How many times a transaction runs before giving up.
pub const MAX_ATTEMPTS: u32 = 5;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CONNECTION_LIFETIME: Duration = Duration::from_secs(60 * 60);
const MAX_IDLE_TIME: Duration = Duration::from_secs(15 * 60);
const INITIAL_BACKOFF: Duration = Duration::from_millis(10);

/// Creates a bounded connection pool and verifies the database is reachable.
pub async fn connect(dsn: &str, max_connections: u32) -> Result<PgPool, sqlx::Error> {
    if max_connections == 0 {
        return Err(sqlx::Error::InvalidArgument(
            "max_connections must be at least 1".to_owned(),
        ));
    }

    let pool = sqlx::postgres::PgPoolOptions::new()
        .min_connections(max_connections.min(2))
        .max_connections(max_connections)
        .max_lifetime(MAX_CONNECTION_LIFETIME)
        .idle_timeout(MAX_IDLE_TIME)
        .acquire_timeout(CONNECT_TIMEOUT)
        .connect(dsn)
        .await?;

    match tokio::time::timeout(CONNECT_TIMEOUT, sqlx::query("SELECT 1").execute(&pool)).await {
        Ok(Ok(_)) => Ok(pool),
        Ok(Err(error)) => {
            pool.close().await;
            Err(error)
        }
        Err(_) => {
            pool.close().await;
            Err(sqlx::Error::PoolTimedOut)
        }
    }
}

/// An error that may be worth retrying.
pub trait Retryable {
    fn retryable(&self) -> bool;
}

impl Retryable for sqlx::Error {
    fn retryable(&self) -> bool {
        match self {
            Self::Database(error) => matches!(error.code().as_deref(), Some("40001" | "40P01")),
            _ => false,
        }
    }
}

impl Retryable for AppError {
    fn retryable(&self) -> bool {
        let mut source = std::error::Error::source(self);
        while let Some(current) = source {
            if let Some(database) = current.downcast_ref::<sqlx::Error>() {
                return database.retryable();
            }
            source = current.source();
        }
        false
    }
}

/// Runs `transaction` again when PostgreSQL aborted it only because it collided
/// with a concurrent transaction. Backoff uses full jitter and doubles each time.
pub async fn retry<F, Fut, T, E>(mut transaction: F) -> Result<T, E>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, E>>,
    E: Retryable,
{
    let mut backoff = INITIAL_BACKOFF;
    let mut attempt = 1;

    loop {
        let error = match transaction().await {
            Ok(value) => return Ok(value),
            Err(error) => error,
        };
        if !error.retryable() || attempt >= MAX_ATTEMPTS {
            return Err(error);
        }

        let ceiling = u64::try_from(backoff.as_millis())
            .unwrap_or(u64::MAX)
            .max(1);
        let wait = rand::rng().random_range(0..ceiling);
        tokio::time::sleep(Duration::from_millis(wait)).await;
        backoff = backoff.saturating_mul(2);
        attempt += 1;
    }
}

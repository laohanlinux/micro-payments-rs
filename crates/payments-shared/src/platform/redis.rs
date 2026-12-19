//! Lazy Redis connections with the short timeouts of a cache.

use std::time::Duration;

use redis::aio::{ConnectionManager, ConnectionManagerConfig};

use crate::platform::errors::AppError;

/// Connects lazily to Redis at `url`, like `redis://localhost:6379/0`. It
/// reconnects by itself, and fails fast: a slow cache must not make every
/// request slow.
pub fn connection_manager(url: &str) -> Result<ConnectionManager, AppError> {
    let client = redis::Client::open(url)
        .map_err(|error| AppError::internal(error).context("redis client"))?;
    let config = ConnectionManagerConfig::new()
        .set_connection_timeout(Some(Duration::from_millis(500)))
        .set_response_timeout(Some(Duration::from_millis(200)))
        .set_number_of_retries(0);
    client
        .get_connection_manager_lazy(config)
        .map_err(|error| AppError::internal(error).context("redis connect"))
}

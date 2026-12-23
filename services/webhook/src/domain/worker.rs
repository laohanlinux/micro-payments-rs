//! Sending due deliveries, and writing down how each attempt went.

use std::{
    future::Future,
    sync::Arc,
    time::{Duration, Instant},
};

use chrono::Utc;
use futures_util::StreamExt as _;
use tokio::sync::Notify;

use payments_shared::platform::{
    errors::{AppError, ErrorCode},
    metrics::{self, CounterVec},
};
use sqlx::PgPool;

use crate::{
    dao::{self as dbw, ClaimedDelivery, RecordAttemptParams},
    domain::signature,
};

/// How long we wait before each retry: a day and a bit, in all, so a receiver
/// that's down overnight still gets everything.
pub const DEFAULT_SCHEDULE: [Duration; 7] = [
    Duration::from_secs(5),
    Duration::from_secs(5 * 60),
    Duration::from_secs(30 * 60),
    Duration::from_secs(2 * 60 * 60),
    Duration::from_secs(5 * 60 * 60),
    Duration::from_secs(10 * 60 * 60),
    Duration::from_secs(10 * 60 * 60),
];

/// How many deliveries a worker claims, and sends, at once.
pub const BATCH_SIZE: usize = 20;

fn attempts_metric() -> &'static std::sync::Arc<CounterVec> {
    static ATTEMPTS: std::sync::OnceLock<std::sync::Arc<CounterVec>> = std::sync::OnceLock::new();
    ATTEMPTS.get_or_init(|| {
        metrics::counter_vec(
            "webhook_attempts_total",
            "Webhook delivery attempts, by what happened next: succeeded, pending or failed.",
            &["state"],
        )
    })
}

/// Sends due deliveries, and writes down how each attempt went.
pub struct Worker {
    pool: PgPool,
    client: reqwest::Client,
    wake: Arc<Notify>,
    /// The wait before each retry: after the last, we give up.
    pub schedule: Vec<Duration>,
    pub batch_size: usize,
}

impl Worker {
    pub fn new(pool: PgPool, client: reqwest::Client) -> Self {
        Self {
            pool,
            client,
            wake: Arc::new(Notify::new()),
            schedule: DEFAULT_SCHEDULE.to_vec(),
            batch_size: BATCH_SIZE,
        }
    }

    /// Makes the worker look for due deliveries now, instead of in a second.
    pub fn wake(&self) {
        self.wake.notify_one();
    }

    /// A callback that wakes this worker, for the API and fan-out.
    pub fn wake_callback(self: &Arc<Self>) -> Arc<dyn Fn() + Send + Sync> {
        let this = Arc::clone(self);
        Arc::new(move || this.wake())
    }

    /// Sends deliveries until `shutdown` completes: whenever it's woken up,
    /// and every second, for retries that come due.
    pub async fn run_until<F: Future<Output = ()>>(&self, shutdown: F) {
        tracing::info!(schedule = ?self.schedule, "webhook worker started");
        tokio::pin!(shutdown);
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        loop {
            tokio::select! {
                biased;
                _ = &mut shutdown => break,
                _ = std::future::ready(()) => {}
            }
            match self.deliver_due().await {
                Ok(n) if n == self.batch_size => continue, // there may be more
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(%error, "deliver webhooks");
                }
            }
            tokio::select! {
                _ = &mut shutdown => break,
                _ = self.wake.notified() => {}
                _ = tick.tick() => {}
            }
        }
    }

    /// Runs until cancelled by dropping the task.
    pub async fn run(&self) {
        self.run_until(std::future::pending()).await;
    }

    /// Claims the deliveries that are due, sends them, and returns how many
    /// there were.
    pub async fn deliver_due(&self) -> Result<usize, AppError> {
        let due = dbw::claim_due(&self.pool, self.batch_size as i32)
            .await
            .map_err(|error| AppError::internal(error).context("claim deliveries"))?;
        let count = due.len();
        futures_util::stream::iter(due.iter())
            .for_each_concurrent(self.batch_size.max(1), |delivery| self.deliver(delivery))
            .await;
        Ok(count)
    }

    /// Makes one attempt, and records it: done, retry later, or give up.
    async fn deliver(&self, delivery: &ClaimedDelivery) {
        let started = Instant::now();
        let (status, result) = self.send(delivery).await;
        let elapsed = i32::try_from(started.elapsed().as_millis()).unwrap_or(i32::MAX);
        let mut params = RecordAttemptParams {
            state: "succeeded".to_owned(),
            retry_in_seconds: 0.0,
            last_status: status,
            last_error: String::new(),
            last_response_ms: elapsed,
            id: delivery.id,
        };
        if let Err(error) = result {
            params.last_error = error.to_string();
            let (state, retry_in) = self.retry(i64::from(delivery.attempts) + 1);
            params.state = state.to_owned();
            params.retry_in_seconds = retry_in;
            tracing::warn!(
                delivery = %delivery.id,
                attempt = delivery.attempts + 1,
                status,
                state = state,
                retry_in_s = retry_in,
                %error,
                "webhook failed"
            );
        } else {
            tracing::info!(
                delivery = %delivery.id,
                attempt = delivery.attempts + 1,
                status,
                ms = elapsed,
                "webhook delivered"
            );
        }
        attempts_metric().inc(&[&params.state]);
        if let Err(error) = dbw::record_attempt(&self.pool, params).await {
            // The lease runs out, and it's sent again.
            tracing::error!(delivery = %delivery.id, %error, "record attempt");
        }
    }

    /// Says what happens after a failed attempt: another one, so many seconds
    /// from now, or none.
    fn retry(&self, attempts: i64) -> (&'static str, f64) {
        let Ok(index) = usize::try_from(attempts - 1) else {
            return ("failed", 0.0);
        };
        let Some(wait) = self.schedule.get(index) else {
            return ("failed", 0.0);
        };
        // Up to a tenth more, at random: when a receiver comes back, its
        // retries arrive spread out, instead of all at once.
        let wait_ms = u64::try_from(wait.as_millis()).unwrap_or(u64::MAX);
        let extra = if wait_ms > 0 {
            rand::Rng::random_range(&mut rand::rng(), 0..=wait_ms / 10)
        } else {
            0
        };
        let total = wait_ms.saturating_add(extra);
        ("pending", total as f64 / 1000.0)
    }

    /// POSTs a delivery, signed. Any 2xx is a success, anything else a failure.
    async fn send(&self, delivery: &ClaimedDelivery) -> (i32, Result<(), AppError>) {
        let mut headers = reqwest::header::HeaderMap::new();
        if let Err(error) = signature::sign(
            &mut headers,
            &delivery.secret,
            &delivery.event_id.to_string(),
            Utc::now(),
            &delivery.payload,
        ) {
            return (0, Err(AppError::internal(std::io::Error::other(error))));
        }
        let request = self
            .client
            .post(&delivery.url)
            .headers(headers)
            .header("Content-Type", "application/json")
            .header("User-Agent", "payments-webhooks/1")
            .body(delivery.payload.clone());
        let mut response = match request.send().await {
            Ok(response) => response,
            Err(error) => {
                return (
                    0,
                    Err(AppError::internal(std::io::Error::other(error.to_string()))),
                );
            }
        };
        let status = response.status().as_u16() as i32;
        // Read a little of the body, so the connection can be reused, but
        // never all of it.
        let mut read = 0_usize;
        while read < 64 * 1024 {
            match response.chunk().await {
                Ok(Some(chunk)) => read += chunk.len(),
                _ => break,
            }
        }
        if !(200..=299).contains(&status) {
            let reason = reqwest::StatusCode::from_u16(status as u16)
                .ok()
                .and_then(|code| code.canonical_reason())
                .unwrap_or("");
            let message = if reason.is_empty() {
                format!("receiver answered {status}")
            } else {
                format!("receiver answered {status} {reason}")
            };
            return (status, Err(AppError::new(ErrorCode::Webhook, message)));
        }
        (status, Ok(()))
    }
}

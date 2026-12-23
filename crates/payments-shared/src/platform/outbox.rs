//! Publishes the events services write to their outbox table to JetStream,
//! oldest first, and marks them published. Delivery is at least once:
//! JetStream drops duplicate copies by the event's ID.

use std::{future::Future, sync::Arc, time::Duration};

use async_nats::jetstream::{self, message::PublishMessage};
use sqlx::{FromRow, PgPool};
use tokio::sync::Notify;

use crate::platform::{
    errors::AppError,
    telemetry::{self, SpanContext},
};

#[derive(Clone)]
pub struct Relay {
    pool: PgPool,
    jetstream: jetstream::Context,
    /// Events per database transaction.
    pub batch_size: usize,
    /// The longest we wait before looking again.
    pub max_wait: Duration,
    /// How long published rows stay for inspection.
    pub retention: Duration,
    /// How often published rows are removed.
    pub cleanup_every: Duration,
}

#[derive(FromRow)]
struct OutboxRow {
    seq: i64,
    event_id: uuid::Uuid,
    subject: String,
    payload: String,
    trace_context: serde_json::Value,
}

impl Relay {
    pub fn new(pool: PgPool, jetstream: jetstream::Context) -> Self {
        Self {
            pool,
            jetstream,
            batch_size: 100,
            max_wait: Duration::from_secs(5),
            retention: Duration::from_secs(24 * 60 * 60),
            cleanup_every: Duration::from_secs(5 * 60),
        }
    }

    /// Publishes up to `batch_size` events, and returns how many.
    pub async fn publish_batch(&self) -> Result<usize, AppError> {
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|error| AppError::internal(error).context("outbox: begin"))?;
        let rows = sqlx::query_as::<_, OutboxRow>(
            r#"
            SELECT seq, event_id, subject, payload::text AS payload, trace_context
            FROM outbox
            WHERE published_at IS NULL
            ORDER BY seq
            LIMIT $1
            FOR UPDATE SKIP LOCKED
            "#,
        )
        .bind(i64::try_from(self.batch_size).unwrap_or(i64::MAX))
        .fetch_all(&mut *transaction)
        .await
        .map_err(|error| AppError::internal(error).context("outbox: query"))?;

        let mut published = Vec::new();
        let mut publish_error = None;
        for row in rows {
            match self.publish(&row).await {
                Ok(()) => published.push(row.seq),
                Err(error) => {
                    publish_error = Some(error);
                    break; // stop here, so no event overtakes this one
                }
            }
        }
        if published.is_empty() {
            return match publish_error {
                Some(error) => Err(error),
                None => Ok(0),
            };
        }
        sqlx::query("UPDATE outbox SET published_at = now() WHERE seq = ANY($1)")
            .bind(&published)
            .execute(&mut *transaction)
            .await
            .map_err(|error| AppError::internal(error).context("outbox: mark published"))?;
        transaction
            .commit()
            .await
            .map_err(|error| AppError::internal(error).context("outbox: commit"))?;
        if let Some(error) = publish_error {
            return Err(error);
        }
        Ok(published.len())
    }

    async fn publish(&self, row: &OutboxRow) -> Result<(), AppError> {
        let carrier = telemetry::carrier_from_value(&row.trace_context);
        let parent = telemetry::extract(&carrier);
        let parent_span_id = parent.as_ref().map(|parent| parent.span_id);
        let trace = parent
            .map(|parent| parent.child())
            .unwrap_or_else(|| SpanContext::new(telemetry::should_sample()));
        let mut span = telemetry::Span::start(
            format!("publish {}", row.subject),
            telemetry::SpanKind::Producer,
            &trace,
            parent_span_id,
        )
        .attribute("messaging.system", "nats")
        .attribute("messaging.destination.name", row.subject.clone())
        .attribute("messaging.message.id", row.event_id.to_string());
        let message = PublishMessage::build()
            .payload(row.payload.clone().into())
            .message_id(row.event_id.to_string())
            .header("traceparent", trace.traceparent());
        let result: Result<(), AppError> = async {
            let ack = self
                .jetstream
                .send_publish(row.subject.clone(), message)
                .await
                .map_err(|error| {
                    AppError::internal(error)
                        .context(format!("outbox: publish {} {}", row.event_id, row.subject))
                })?;
            ack.await.map_err(|error| {
                AppError::internal(error)
                    .context(format!("outbox: publish {} {}", row.event_id, row.subject))
            })?;
            Ok(())
        }
        .await;
        match &result {
            Ok(()) => span.set_status(telemetry::SpanStatus::Ok),
            Err(error) => {
                span.set_attribute("error", error.to_string());
                span.set_status(telemetry::SpanStatus::Error(error.to_string()));
            }
        }
        span.finish();
        result
    }

    /// Removes published rows older than `retention`. Unpublished rows are
    /// never touched: they are still the relay's work.
    pub async fn cleanup(&self) -> Result<u64, AppError> {
        if self.retention.is_zero() {
            return Ok(0);
        }
        let deleted = sqlx::query(
            r#"
            DELETE FROM outbox
            WHERE published_at IS NOT NULL
              AND published_at < now() - make_interval(secs => $1)
            "#,
        )
        .bind(self.retention.as_secs_f64())
        .execute(&self.pool)
        .await
        .map_err(|error| AppError::internal(error).context("outbox: cleanup"))?;
        Ok(deleted.rows_affected())
    }

    /// Publishes events until `shutdown` completes. After a full batch it
    /// goes again right away. Otherwise it waits until Postgres says there
    /// are new events, or for a while that doubles each time there's nothing.
    pub async fn run_until<F: Future<Output = ()>>(&self, shutdown: F) {
        tracing::info!(batch_size = self.batch_size, "outbox relay started");
        let wake = Arc::new(Notify::new());
        let listener = tokio::spawn({
            let relay = self.clone();
            let wake = wake.clone();
            async move { relay.listen(wake).await }
        });
        let cleanup = tokio::spawn({
            let relay = self.clone();
            async move { relay.cleanup_loop().await }
        });
        tokio::pin!(shutdown);
        let min_wait = Duration::from_millis(50);
        let mut wait = min_wait;
        loop {
            tokio::select! {
                biased;
                _ = &mut shutdown => break,
                _ = std::future::ready(()) => {}
            }
            match self.publish_batch().await {
                Ok(count) if count == self.batch_size => {
                    wait = min_wait;
                    continue;
                }
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(%error, "outbox relay: publish failed, will retry");
                }
            }
            tokio::select! {
                _ = &mut shutdown => break,
                _ = wake.notified() => {
                    wait = min_wait;
                }
                _ = tokio::time::sleep(wait) => {
                    wait = (wait * 2).min(self.max_wait);
                }
            }
        }
        listener.abort();
        cleanup.abort();
    }

    pub async fn run(&self) {
        self.run_until(std::future::pending()).await;
    }

    async fn cleanup_loop(&self) {
        if self.cleanup_every.is_zero() {
            return;
        }
        let mut ticker = tokio::time::interval(self.cleanup_every);
        ticker.tick().await;
        loop {
            ticker.tick().await;
            match self.cleanup().await {
                Ok(0) => {}
                Ok(count) => tracing::info!(count, "deleted published outbox rows"),
                Err(error) => tracing::warn!(%error, "outbox cleanup failed"),
            }
        }
    }

    async fn listen(&self, wake: Arc<Notify>) {
        loop {
            match self.wait_for_notifications(&wake).await {
                Ok(()) => {}
                Err(error) => {
                    tracing::warn!(%error, "outbox relay: listen failed, polling only");
                }
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    }

    async fn wait_for_notifications(&self, wake: &Notify) -> Result<(), AppError> {
        let mut listener = sqlx::postgres::PgListener::connect_with(&self.pool)
            .await
            .map_err(|error| AppError::internal(error).context("outbox: listen"))?;
        listener
            .listen("outbox")
            .await
            .map_err(|error| AppError::internal(error).context("outbox: listen"))?;
        loop {
            listener
                .recv()
                .await
                .map_err(|error| AppError::internal(error).context("outbox: listen"))?;
            wake.notify_one();
        }
    }
}

#[allow(dead_code)]
fn _assert_row(_: sqlx::postgres::PgRow) {}

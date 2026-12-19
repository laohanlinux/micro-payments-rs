//! What we sent, and what we gave up on.

use std::{future::Future, time::Duration};

use sqlx::PgPool;
use uuid::Uuid;

use micro_payments_rs::platform::errors::AppError;

use crate::{
    dao::notification::{self as dbn, DeadLetter, InsertDeadLetterParams, MarkReplayedParams},
    domain::message::{Message, transient},
};

/// How long a claimed notification is reserved for one worker. A retry can
/// take it over after this, if the worker died mid-delivery.
pub const DELIVERY_LEASE: Duration = Duration::from_secs(60);

const CLAIM_SQL: &str = r#"
INSERT INTO notifications (event_id, user_id, recipient, subject, status, locked_at)
VALUES ($1, $2, $3, $4, 'sending', now())
ON CONFLICT (event_id) DO UPDATE
SET locked_at = now()
WHERE notifications.status = 'sending'
  AND (notifications.locked_at IS NULL
       OR notifications.locked_at < now() - make_interval(secs => $5))
RETURNING event_id
"#;

const STATE_SQL: &str = "SELECT status FROM notifications WHERE event_id = $1";

const MARK_SENT_SQL: &str = r#"
UPDATE notifications
SET status = 'sent', sent_at = now(), locked_at = NULL
WHERE event_id = $1 AND status = 'sending'
"#;

const CLEAR_LEASE_SQL: &str = r#"
UPDATE notifications SET locked_at = NULL
WHERE event_id = $1 AND status = 'sending'
"#;

/// Remembers what we sent, and what we gave up on.
#[derive(Clone)]
pub struct Store {
    pool: PgPool,
}

impl Store {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Claims `message`, sends it, and marks it sent. The claim and the send
    /// are separate: an SMTP call must not hold a database transaction open.
    /// A failed send clears the lease so the next delivery can try again.
    pub async fn deliver<F, Fut>(&self, message: &Message, send: F) -> Result<bool, AppError>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<(), AppError>>,
    {
        let claimed: Option<Uuid> = sqlx::query_scalar(CLAIM_SQL)
            .bind(message.event_id)
            .bind(message.user_id)
            .bind(&message.to)
            .bind(&message.subject)
            .bind(DELIVERY_LEASE.as_secs() as i64)
            .fetch_optional(&self.pool)
            .await
            .map_err(|error| AppError::internal(error).context("claim notification"))?;
        if claimed.is_none() {
            self.notification_state(message.event_id).await?;
            return Ok(false);
        }

        if let Err(error) = send().await {
            self.clear_lease(message.event_id).await;
            return Err(error.context("send notification"));
        }
        self.mark_sent(message.event_id).await?;
        Ok(true)
    }

    /// Tells a delivery that lost the claim whether the event was already
    /// sent, or another worker is still sending it.
    async fn notification_state(&self, id: Uuid) -> Result<(), AppError> {
        let status: Option<String> = sqlx::query_scalar(STATE_SQL)
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|error| AppError::internal(error).context("get notification state"))?;
        match status.as_deref() {
            Some("sent") => Ok(()),
            _ => Err(transient("notification delivery already in progress")),
        }
    }

    /// Records a completed delivery. It keeps working if the request that
    /// started the delivery was canceled: the email has already gone out.
    async fn mark_sent(&self, id: Uuid) -> Result<(), AppError> {
        let update = sqlx::query(MARK_SENT_SQL).bind(id).execute(&self.pool);
        match tokio::time::timeout(Duration::from_secs(5), update).await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(error)) => Err(AppError::internal(error).context("mark notification sent")),
            Err(_) => Err(transient("mark notification sent timed out")),
        }
    }

    /// Makes a failed delivery claimable immediately.
    async fn clear_lease(&self, id: Uuid) {
        let update = sqlx::query(CLEAR_LEASE_SQL).bind(id).execute(&self.pool);
        match tokio::time::timeout(Duration::from_secs(5), update).await {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => tracing::warn!(%error, "clear notification lease"),
            Err(_) => tracing::warn!("clear notification lease timed out"),
        }
    }

    /// Keeps a message we gave up on, and why.
    pub async fn dead_letter(&self, letter: InsertDeadLetterParams) -> Result<(), AppError> {
        let stream = letter.stream.clone();
        let seq = letter.seq;
        dbn::insert_dead_letter(&self.pool, letter)
            .await
            .map_err(|error| {
                AppError::internal(error).context(format!("dead letter {stream} {seq}"))
            })
    }

    /// Returns the dead letters nobody has replayed yet, oldest first.
    pub async fn dead_letters(&self) -> Result<Vec<DeadLetter>, AppError> {
        dbn::list_dead_letters(&self.pool)
            .await
            .map_err(|error| AppError::internal(error).context("list dead letters"))
    }

    /// Marks a dead letter as handled after all.
    pub async fn replayed(&self, letter: &DeadLetter) -> Result<(), AppError> {
        dbn::mark_replayed(
            &self.pool,
            MarkReplayedParams {
                stream: letter.stream.clone(),
                seq: letter.seq,
            },
        )
        .await
        .map_err(|error| AppError::internal(error).context("mark dead letter replayed"))
    }
}

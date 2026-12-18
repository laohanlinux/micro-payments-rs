//! Turns events into messages, and sends each one once.

use std::{sync::Arc, time::Duration};

use crate::{
    events,
    notification::{
        message::{compose, is_permanent, permanent},
        sender::Sender,
        store::Store,
        users::Users,
    },
    platform::errors::AppError,
};

/// How many deliveries of a message before it's a dead letter.
pub const DEFAULT_MAX_ATTEMPTS: u32 = 5;
/// The first retry's delay.
pub const DEFAULT_BACKOFF: Duration = Duration::from_secs(1);

#[derive(Clone)]
pub struct Notifier {
    pub store: Store,
    pub users: Arc<dyn Users>,
    pub sender: Arc<dyn Sender>,
    pub max_attempts: u32,
    pub backoff: Duration,
}

impl Notifier {
    pub fn new(store: Store, users: Arc<dyn Users>, sender: Arc<dyn Sender>) -> Self {
        Self {
            store,
            users,
            sender,
            max_attempts: DEFAULT_MAX_ATTEMPTS,
            backoff: DEFAULT_BACKOFF,
        }
    }

    /// Sends the message `event` deserves, unless it was sent before. Calling
    /// it again with the same event is safe: that's what makes us idempotent.
    pub async fn notify(&self, event: &events::Envelope) -> Result<(), AppError> {
        let Some(mut message) = compose(event)? else {
            return Ok(());
        };
        message.to = self.users.email(message.user_id).await?;
        let sent = self
            .store
            .deliver(&message, || self.sender.send(&message))
            .await?;
        if !sent {
            tracing::info!(r#type = %event.event_type, "already sent, skipping");
            return Ok(());
        }
        tracing::info!(r#type = %event.event_type, to = %message.to, "notification sent");
        Ok(())
    }

    /// Decodes a message's event, and notifies about it.
    pub async fn process(&self, data: &[u8]) -> Result<(), AppError> {
        let event: events::Envelope = serde_json::from_slice(data)
            .map_err(|error| permanent(format!("decode event: {error}")))?;
        if event.id.is_nil() {
            return Err(permanent(format!("event {:?} has no ID", event.event_type)));
        }
        self.notify(&event).await
    }

    /// Sends the dead letters again, through the same code, and marks the
    /// ones that work. `notify` is idempotent, so replaying never sends twice.
    pub async fn replay(&self) -> Result<usize, AppError> {
        let letters = self.store.dead_letters().await?;
        let mut replayed = 0;
        for letter in letters {
            let result =
                tokio::time::timeout(Duration::from_secs(15), self.process(&letter.payload))
                    .await
                    .unwrap_or_else(|_| Err(permanent("replay timed out")));
            if let Err(error) = result {
                tracing::warn!(
                    stream = %letter.stream,
                    seq = letter.seq,
                    %error,
                    "replay failed, keeping it"
                );
                continue;
            }
            self.store.replayed(&letter).await?;
            replayed += 1;
        }
        Ok(replayed)
    }

    pub fn is_permanent(error: &AppError) -> bool {
        is_permanent(error)
    }
}

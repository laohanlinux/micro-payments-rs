//! Event enqueueing, in the transaction that made the event happen.

use serde::Serialize;
use sqlx::PgConnection;
use uuid::Uuid;

use payments_shared::{
    events::{Event, wallet as wallet_events},
    money::Currency,
    platform::{errors::AppError, request_context},
};

use crate::{
    dao::{InsertOutboxEventParams, insert_outbox_event},
    domain::model::Account,
};

/// The wallet an event describes.
pub fn event_wallet(account: &Account) -> Result<wallet_events::Wallet, AppError> {
    let currency = Currency::try_from(account.currency.as_str())
        .map_err(|error| AppError::internal(std::io::Error::other(error.to_string())))?;
    Ok(wallet_events::Wallet {
        id: account.id,
        owner_id: account.owner_id.unwrap_or_default(),
        currency,
    })
}

pub async fn enqueue<T: Serialize>(
    connection: &mut PgConnection,
    event_type: &str,
    aggregate_id: Uuid,
    data: &T,
) -> Result<(), AppError> {
    let event = Event::new(event_type, aggregate_id, data);
    let payload = serde_json::to_string(&event).map_err(AppError::internal)?;

    insert_outbox_event(
        &mut *connection,
        InsertOutboxEventParams {
            event_id: event.id,
            subject: wallet_events::subject(event_type),
            payload,
            trace_context: request_context::trace_carrier(),
        },
    )
    .await
    .map_err(|error| AppError::internal(error).context(format!("enqueue event {event_type}")))?;
    Ok(())
}

/// The WALLET stream configuration: every event, kept for thirty days.
pub fn stream_config(replicas: usize) -> async_nats::jetstream::stream::Config {
    async_nats::jetstream::stream::Config {
        name: wallet_events::STREAM.to_owned(),
        description: Some("Everything that happens to wallets".to_owned()),
        subjects: vec![wallet_events::subject(">")],
        storage: async_nats::jetstream::stream::StorageType::File,
        num_replicas: replicas,
        retention: async_nats::jetstream::stream::RetentionPolicy::Limits,
        max_age: std::time::Duration::from_secs(30 * 24 * 60 * 60),
        max_bytes: 1 << 30,
        discard: async_nats::jetstream::stream::DiscardPolicy::Old,
        duplicate_window: std::time::Duration::from_secs(10 * 60),
        ..Default::default()
    }
}

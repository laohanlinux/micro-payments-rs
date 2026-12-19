//! Event enqueueing, in the transaction that made the event happen.

use serde::Serialize;
use sqlx::PgConnection;
use uuid::Uuid;

use micro_payments_rs::{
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

//! Transfer event contract: stream, subjects, types, and payload.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::money::Currency;

pub const STREAM: &str = "TRANSFER";

pub const COMPLETED: &str = "transfer.completed.v1";
pub const FAILED: &str = "transfer.failed.v1";
pub const REVIEW_REQUIRED: &str = "transfer.review_required.v1";

/// The subject events of type `event_type` are published on.
pub fn subject(event_type: &str) -> String {
    format!(
        "transfer.events.{}",
        event_type.strip_prefix("transfer.").unwrap_or(event_type)
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transfer {
    pub id: Uuid,
    pub user_id: Uuid,
    pub from_wallet_id: Uuid,
    pub to_wallet_id: Uuid,
    pub amount: i64,
    pub currency: Currency,
    pub state: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub failure_reason: String,
}

/// The TRANSFER stream configuration.
pub fn stream_config(replicas: usize) -> async_nats::jetstream::stream::Config {
    async_nats::jetstream::stream::Config {
        name: STREAM.to_owned(),
        subjects: vec!["transfer.events.>".to_owned()],
        storage: async_nats::jetstream::stream::StorageType::File,
        num_replicas: replicas,
        max_age: std::time::Duration::from_secs(30 * 24 * 60 * 60),
        duplicate_window: std::time::Duration::from_secs(10 * 60),
        ..Default::default()
    }
}

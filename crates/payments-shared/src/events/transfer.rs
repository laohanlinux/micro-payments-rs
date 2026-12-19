//! Transfer event contract: stream, subjects, types, and payload.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};
use serde_json::Value;
use uuid::Uuid;

use crate::{events::codec, money::Currency, proto::generated::events::v1 as pb};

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transfer {
    pub id: Uuid,
    pub user_id: Uuid,
    pub from_wallet_id: Uuid,
    pub to_wallet_id: Uuid,
    pub amount: i64,
    pub currency: Currency,
    pub state: String,
    pub failure_reason: String,
}

impl From<&Transfer> for pb::Transfer {
    fn from(value: &Transfer) -> Self {
        Self {
            id: value.id.to_string(),
            user_id: value.user_id.to_string(),
            from_wallet_id: value.from_wallet_id.to_string(),
            to_wallet_id: value.to_wallet_id.to_string(),
            amount: value.amount,
            currency: value.currency.to_string(),
            state: value.state.clone(),
            failure_reason: value.failure_reason.clone(),
        }
    }
}

impl TryFrom<pb::Transfer> for Transfer {
    type Error = String;

    fn try_from(value: pb::Transfer) -> Result<Self, Self::Error> {
        Ok(Self {
            id: codec::parse_uuid(&value.id, "id")?,
            user_id: codec::parse_uuid(&value.user_id, "user_id")?,
            from_wallet_id: codec::parse_uuid(&value.from_wallet_id, "from_wallet_id")?,
            to_wallet_id: codec::parse_uuid(&value.to_wallet_id, "to_wallet_id")?,
            amount: value.amount,
            currency: Currency::try_from(value.currency.as_str())
                .map_err(|error| error.to_string())?,
            state: value.state,
            failure_reason: value.failure_reason,
        })
    }
}

impl Serialize for Transfer {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        codec::transfer_to_json(&pb::Transfer::from(self)).serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Transfer {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        let message = codec::transfer_from_json(&value).map_err(D::Error::custom)?;
        Self::try_from(message).map_err(D::Error::custom)
    }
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

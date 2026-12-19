//! The event envelope and service event contracts.

pub mod transfer;
pub mod wallet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use uuid::Uuid;

/// The envelope every published event travels in; `type` says what `data` holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event<T> {
    pub id: Uuid,
    #[serde(rename = "type")]
    pub event_type: String,
    pub aggregate_id: Uuid,
    pub occurred_at: DateTime<Utc>,
    pub data: T,
}

/// An event whose payload has not been decoded yet.
pub type Envelope = Event<Value>;

impl<T> Event<T> {
    /// Creates an event stamped with a time-ordered UUID and the current UTC time.
    pub fn new(event_type: impl Into<String>, aggregate_id: Uuid, data: T) -> Self {
        Self {
            id: Uuid::now_v7(),
            event_type: event_type.into(),
            aggregate_id,
            occurred_at: Utc::now(),
            data,
        }
    }
}

impl<T: Serialize> Event<T> {
    pub fn into_envelope(self) -> Result<Envelope, serde_json::Error> {
        let data = serde_json::to_value(self.data)?;
        Ok(Event {
            id: self.id,
            event_type: self.event_type,
            aggregate_id: self.aggregate_id,
            occurred_at: self.occurred_at,
            data,
        })
    }
}

impl Event<Value> {
    pub fn decode<T: DeserializeOwned>(self) -> Result<Event<T>, serde_json::Error> {
        let data = serde_json::from_value(self.data)?;
        Ok(Event {
            id: self.id,
            event_type: self.event_type,
            aggregate_id: self.aggregate_id,
            occurred_at: self.occurred_at,
            data,
        })
    }
}

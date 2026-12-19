//! The event envelope and service event contracts.
//!
//! Payload schemas and envelope metadata are defined in
//! `proto/events/v1/events.proto`. On NATS JetStream and in the outbox, events
//! keep the existing JSON wire format; the envelope's `event_type` is the
//! JSON key `type`.

mod codec;
pub mod transfer;
pub mod wallet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _, ser::Error as _};
use serde_json::Value;
use uuid::Uuid;

use crate::proto::generated::events::v1 as pb;

/// The envelope every published event travels in; `type` says what `data` holds.
#[derive(Debug, Clone, PartialEq)]
pub struct Event<T> {
    pub id: Uuid,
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

impl<T: Serialize> Serialize for Event<T> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let metadata = pb::EventMetadata {
            id: self.id.to_string(),
            event_type: self.event_type.clone(),
            aggregate_id: self.aggregate_id.to_string(),
            occurred_at: Some(codec::datetime_to_timestamp(self.occurred_at)),
        };
        let mut object = codec::metadata_to_json(&metadata).map_err(S::Error::custom)?;
        let data = serde_json::to_value(&self.data).map_err(S::Error::custom)?;
        object.insert("data".to_owned(), data);
        Value::Object(object).serialize(serializer)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Event<T> {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        let (metadata, data) = codec::metadata_from_json(&value).map_err(D::Error::custom)?;
        let id = codec::parse_uuid(&metadata.id, "id").map_err(D::Error::custom)?;
        let aggregate_id =
            codec::parse_uuid(&metadata.aggregate_id, "aggregate_id").map_err(D::Error::custom)?;
        let occurred_at = metadata
            .occurred_at
            .as_ref()
            .ok_or_else(|| D::Error::custom("missing field `occurred_at`"))?;
        let occurred_at = codec::timestamp_to_datetime(occurred_at).map_err(D::Error::custom)?;
        let data = T::deserialize(data).map_err(D::Error::custom)?;
        Ok(Event {
            id,
            event_type: metadata.event_type,
            aggregate_id,
            occurred_at,
            data,
        })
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
    pub fn decode<T: serde::de::DeserializeOwned>(self) -> Result<Event<T>, serde_json::Error> {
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

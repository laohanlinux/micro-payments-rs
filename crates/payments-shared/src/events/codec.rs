//! JSON wire codec for the protobuf event contracts.
//!
//! Events travel as JSON on NATS JetStream and are stored in the outbox as
//! JSON text. The protobuf messages in `proto/events/v1/events.proto` are the
//! schema, and this module preserves the existing snake_case JSON field names
//! and value encodings, including the envelope's `type` key.

use chrono::{DateTime, Utc};
use prost_types::Timestamp;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::proto::generated::events::v1 as pb;

fn object<'a>(value: &'a Value, what: &str) -> Result<&'a Map<String, Value>, String> {
    value
        .as_object()
        .ok_or_else(|| format!("{what} must be an object"))
}

fn required_string(object: &Map<String, Value>, field: &str) -> Result<String, String> {
    object
        .get(field)
        .ok_or_else(|| format!("missing field `{field}`"))?
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("field `{field}` must be a string"))
}

fn optional_string(object: &Map<String, Value>, field: &str) -> Result<String, String> {
    match object.get(field) {
        None => Ok(String::new()),
        Some(value) => value
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| format!("field `{field}` must be a string")),
    }
}

fn required_i64(object: &Map<String, Value>, field: &str) -> Result<i64, String> {
    object
        .get(field)
        .ok_or_else(|| format!("missing field `{field}`"))?
        .as_i64()
        .ok_or_else(|| format!("field `{field}` must be an integer"))
}

pub(crate) fn parse_uuid(value: &str, field: &str) -> Result<Uuid, String> {
    Uuid::parse_str(value).map_err(|error| format!("field `{field}` is not a UUID: {error}"))
}

pub(crate) fn datetime_to_timestamp(value: DateTime<Utc>) -> Timestamp {
    Timestamp {
        seconds: value.timestamp(),
        nanos: i32::try_from(value.timestamp_subsec_nanos()).unwrap_or(0),
    }
}

pub(crate) fn timestamp_to_datetime(value: &Timestamp) -> Result<DateTime<Utc>, String> {
    let nanos = u32::try_from(value.nanos)
        .ok()
        .filter(|nanos| *nanos < 1_000_000_000)
        .ok_or_else(|| "invalid timestamp nanos".to_owned())?;
    DateTime::from_timestamp(value.seconds, nanos).ok_or_else(|| "invalid timestamp".to_owned())
}

pub(crate) fn metadata_to_json(metadata: &pb::EventMetadata) -> Result<Map<String, Value>, String> {
    let occurred_at = metadata
        .occurred_at
        .as_ref()
        .ok_or_else(|| "missing field `occurred_at`".to_owned())?;
    let occurred_at = timestamp_to_datetime(occurred_at)?;
    let occurred_at = serde_json::to_value(occurred_at)
        .map_err(|error| format!("encode occurred_at: {error}"))?;
    let mut object = Map::new();
    object.insert("id".to_owned(), Value::String(metadata.id.clone()));
    object.insert(
        "type".to_owned(),
        Value::String(metadata.event_type.clone()),
    );
    object.insert(
        "aggregate_id".to_owned(),
        Value::String(metadata.aggregate_id.clone()),
    );
    object.insert("occurred_at".to_owned(), occurred_at);
    Ok(object)
}

pub(crate) fn metadata_from_json(value: &Value) -> Result<(pb::EventMetadata, Value), String> {
    let object = object(value, "event")?;
    let occurred_at = object
        .get("occurred_at")
        .ok_or_else(|| "missing field `occurred_at`".to_owned())?;
    let occurred_at = serde_json::from_value::<DateTime<Utc>>(occurred_at.clone())
        .map_err(|error| format!("field `occurred_at` is not a timestamp: {error}"))?;
    let data = object
        .get("data")
        .cloned()
        .ok_or_else(|| "missing field `data`".to_owned())?;
    let metadata = pb::EventMetadata {
        id: required_string(object, "id")?,
        event_type: required_string(object, "type")?,
        aggregate_id: required_string(object, "aggregate_id")?,
        occurred_at: Some(datetime_to_timestamp(occurred_at)),
    };
    Ok((metadata, data))
}

fn wallet_to_json(wallet: &pb::Wallet) -> Value {
    json!({
        "id": wallet.id,
        "owner_id": wallet.owner_id,
        "currency": wallet.currency,
    })
}

fn wallet_from_json(value: &Value) -> Result<pb::Wallet, String> {
    let object = object(value, "wallet")?;
    Ok(pb::Wallet {
        id: required_string(object, "id")?,
        owner_id: required_string(object, "owner_id")?,
        currency: required_string(object, "currency")?,
    })
}

pub(crate) fn transfer_to_json(transfer: &pb::Transfer) -> Value {
    let mut object = Map::new();
    object.insert("id".to_owned(), Value::String(transfer.id.clone()));
    object.insert(
        "user_id".to_owned(),
        Value::String(transfer.user_id.clone()),
    );
    object.insert(
        "from_wallet_id".to_owned(),
        Value::String(transfer.from_wallet_id.clone()),
    );
    object.insert(
        "to_wallet_id".to_owned(),
        Value::String(transfer.to_wallet_id.clone()),
    );
    object.insert("amount".to_owned(), Value::from(transfer.amount));
    object.insert(
        "currency".to_owned(),
        Value::String(transfer.currency.clone()),
    );
    object.insert("state".to_owned(), Value::String(transfer.state.clone()));
    if !transfer.failure_reason.is_empty() {
        object.insert(
            "failure_reason".to_owned(),
            Value::String(transfer.failure_reason.clone()),
        );
    }
    Value::Object(object)
}

pub(crate) fn transfer_from_json(value: &Value) -> Result<pb::Transfer, String> {
    let object = object(value, "transfer")?;
    Ok(pb::Transfer {
        id: required_string(object, "id")?,
        user_id: required_string(object, "user_id")?,
        from_wallet_id: required_string(object, "from_wallet_id")?,
        to_wallet_id: required_string(object, "to_wallet_id")?,
        amount: required_i64(object, "amount")?,
        currency: required_string(object, "currency")?,
        state: required_string(object, "state")?,
        failure_reason: optional_string(object, "failure_reason")?,
    })
}

pub(crate) fn wallet_event_to_json(wallet: &pb::Wallet) -> Value {
    wallet_to_json(wallet)
}

pub(crate) fn wallet_event_from_json(value: &Value) -> Result<pb::Wallet, String> {
    wallet_from_json(value)
}

pub(crate) fn deposit_to_json(deposit: &pb::Deposit) -> Result<Value, String> {
    let wallet = deposit
        .wallet
        .as_ref()
        .ok_or_else(|| "missing field `wallet`".to_owned())?;
    Ok(json!({
        "transaction_id": deposit.transaction_id,
        "wallet": wallet_to_json(wallet),
        "amount": deposit.amount,
    }))
}

pub(crate) fn deposit_from_json(value: &Value) -> Result<pb::Deposit, String> {
    let object = object(value, "deposit")?;
    let wallet = object
        .get("wallet")
        .ok_or_else(|| "missing field `wallet`".to_owned())?;
    Ok(pb::Deposit {
        transaction_id: required_string(object, "transaction_id")?,
        wallet: Some(wallet_from_json(wallet)?),
        amount: required_i64(object, "amount")?,
    })
}

pub(crate) fn wallet_transfer_to_json(transfer: &pb::WalletTransfer) -> Result<Value, String> {
    let from = transfer
        .from
        .as_ref()
        .ok_or_else(|| "missing field `from`".to_owned())?;
    let to = transfer
        .to
        .as_ref()
        .ok_or_else(|| "missing field `to`".to_owned())?;
    Ok(json!({
        "transaction_id": transfer.transaction_id,
        "from": wallet_to_json(from),
        "to": wallet_to_json(to),
        "amount": transfer.amount,
    }))
}

pub(crate) fn wallet_transfer_from_json(value: &Value) -> Result<pb::WalletTransfer, String> {
    let object = object(value, "transfer")?;
    let from = object
        .get("from")
        .ok_or_else(|| "missing field `from`".to_owned())?;
    let to = object
        .get("to")
        .ok_or_else(|| "missing field `to`".to_owned())?;
    Ok(pb::WalletTransfer {
        transaction_id: required_string(object, "transaction_id")?,
        from: Some(wallet_from_json(from)?),
        to: Some(wallet_from_json(to)?),
        amount: required_i64(object, "amount")?,
    })
}

pub(crate) fn conversion_to_json(conversion: &pb::Conversion) -> Result<Value, String> {
    let from = conversion
        .from
        .as_ref()
        .ok_or_else(|| "missing field `from`".to_owned())?;
    let to = conversion
        .to
        .as_ref()
        .ok_or_else(|| "missing field `to`".to_owned())?;
    Ok(json!({
        "transaction_id": conversion.transaction_id,
        "quote_id": conversion.quote_id,
        "from": wallet_to_json(from),
        "to": wallet_to_json(to),
        "sold": conversion.sold,
        "fee": conversion.fee,
        "bought": conversion.bought,
        "rate": conversion.rate,
    }))
}

pub(crate) fn conversion_from_json(value: &Value) -> Result<pb::Conversion, String> {
    let object = object(value, "conversion")?;
    let from = object
        .get("from")
        .ok_or_else(|| "missing field `from`".to_owned())?;
    let to = object
        .get("to")
        .ok_or_else(|| "missing field `to`".to_owned())?;
    Ok(pb::Conversion {
        transaction_id: required_string(object, "transaction_id")?,
        quote_id: required_string(object, "quote_id")?,
        from: Some(wallet_from_json(from)?),
        to: Some(wallet_from_json(to)?),
        sold: required_i64(object, "sold")?,
        fee: required_i64(object, "fee")?,
        bought: required_i64(object, "bought")?,
        rate: required_string(object, "rate")?,
    })
}

//! Wallet event contract: stream, subjects, types, and payloads.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::money::{Currency, Rate};

pub const STREAM: &str = "WALLET";

pub const WALLET_CREATED: &str = "wallet.wallet.created.v1";
pub const DEPOSIT_COMPLETED: &str = "wallet.deposit.completed.v1";
pub const TRANSFER_COMPLETED: &str = "wallet.transfer.completed.v1";
pub const CONVERSION_COMPLETED: &str = "wallet.conversion.completed.v1";

/// The subject events of type `event_type` are published on.
pub fn subject(event_type: &str) -> String {
    format!(
        "wallet.events.{}",
        event_type.strip_prefix("wallet.").unwrap_or(event_type)
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wallet {
    pub id: Uuid,
    pub owner_id: Uuid,
    pub currency: Currency,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deposit {
    pub transaction_id: Uuid,
    pub wallet: Wallet,
    /// Minor units of the wallet's currency.
    pub amount: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transfer {
    pub transaction_id: Uuid,
    pub from: Wallet,
    pub to: Wallet,
    pub amount: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conversion {
    pub transaction_id: Uuid,
    pub quote_id: Uuid,
    pub from: Wallet,
    pub to: Wallet,
    /// Minor units of `from`'s currency.
    pub sold: i64,
    /// On top, in `from`'s currency.
    pub fee: i64,
    /// Minor units of `to`'s currency.
    pub bought: i64,
    pub rate: Rate,
}

/// The WALLET stream configuration: every event, kept for thirty days.
pub fn stream_config(replicas: usize) -> async_nats::jetstream::stream::Config {
    async_nats::jetstream::stream::Config {
        name: STREAM.to_owned(),
        description: Some("Everything that happens to wallets".to_owned()),
        subjects: vec!["wallet.events.>".to_owned()],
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

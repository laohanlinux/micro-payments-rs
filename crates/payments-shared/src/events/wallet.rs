//! Wallet event contract: stream, subjects, types, and payloads.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _, ser::Error as _};
use serde_json::Value;
use uuid::Uuid;

use crate::{
    events::codec,
    money::{Currency, Rate},
    proto::generated::events::v1 as pb,
};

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wallet {
    pub id: Uuid,
    pub owner_id: Uuid,
    pub currency: Currency,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deposit {
    pub transaction_id: Uuid,
    pub wallet: Wallet,
    /// Minor units of the wallet's currency.
    pub amount: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transfer {
    pub transaction_id: Uuid,
    pub from: Wallet,
    pub to: Wallet,
    pub amount: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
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

impl From<&Wallet> for pb::Wallet {
    fn from(value: &Wallet) -> Self {
        Self {
            id: value.id.to_string(),
            owner_id: value.owner_id.to_string(),
            currency: value.currency.to_string(),
        }
    }
}

impl TryFrom<pb::Wallet> for Wallet {
    type Error = String;

    fn try_from(value: pb::Wallet) -> Result<Self, Self::Error> {
        Ok(Self {
            id: codec::parse_uuid(&value.id, "id")?,
            owner_id: codec::parse_uuid(&value.owner_id, "owner_id")?,
            currency: Currency::try_from(value.currency.as_str())
                .map_err(|error| error.to_string())?,
        })
    }
}

impl From<&Deposit> for pb::Deposit {
    fn from(value: &Deposit) -> Self {
        Self {
            transaction_id: value.transaction_id.to_string(),
            wallet: Some((&value.wallet).into()),
            amount: value.amount,
        }
    }
}

impl TryFrom<pb::Deposit> for Deposit {
    type Error = String;

    fn try_from(value: pb::Deposit) -> Result<Self, Self::Error> {
        Ok(Self {
            transaction_id: codec::parse_uuid(&value.transaction_id, "transaction_id")?,
            wallet: Wallet::try_from(
                value
                    .wallet
                    .ok_or_else(|| "missing field `wallet`".to_owned())?,
            )?,
            amount: value.amount,
        })
    }
}

impl From<&Transfer> for pb::WalletTransfer {
    fn from(value: &Transfer) -> Self {
        Self {
            transaction_id: value.transaction_id.to_string(),
            from: Some((&value.from).into()),
            to: Some((&value.to).into()),
            amount: value.amount,
        }
    }
}

impl TryFrom<pb::WalletTransfer> for Transfer {
    type Error = String;

    fn try_from(value: pb::WalletTransfer) -> Result<Self, Self::Error> {
        Ok(Self {
            transaction_id: codec::parse_uuid(&value.transaction_id, "transaction_id")?,
            from: Wallet::try_from(
                value
                    .from
                    .ok_or_else(|| "missing field `from`".to_owned())?,
            )?,
            to: Wallet::try_from(value.to.ok_or_else(|| "missing field `to`".to_owned())?)?,
            amount: value.amount,
        })
    }
}

impl From<&Conversion> for pb::Conversion {
    fn from(value: &Conversion) -> Self {
        Self {
            transaction_id: value.transaction_id.to_string(),
            quote_id: value.quote_id.to_string(),
            from: Some((&value.from).into()),
            to: Some((&value.to).into()),
            sold: value.sold,
            fee: value.fee,
            bought: value.bought,
            rate: value.rate.to_string(),
        }
    }
}

impl TryFrom<pb::Conversion> for Conversion {
    type Error = String;

    fn try_from(value: pb::Conversion) -> Result<Self, Self::Error> {
        Ok(Self {
            transaction_id: codec::parse_uuid(&value.transaction_id, "transaction_id")?,
            quote_id: codec::parse_uuid(&value.quote_id, "quote_id")?,
            from: Wallet::try_from(
                value
                    .from
                    .ok_or_else(|| "missing field `from`".to_owned())?,
            )?,
            to: Wallet::try_from(value.to.ok_or_else(|| "missing field `to`".to_owned())?)?,
            sold: value.sold,
            fee: value.fee,
            bought: value.bought,
            rate: Rate::parse(&value.rate).map_err(|error| error.to_string())?,
        })
    }
}

impl Serialize for Wallet {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        codec::wallet_event_to_json(&pb::Wallet::from(self)).serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Wallet {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        let message = codec::wallet_event_from_json(&value).map_err(D::Error::custom)?;
        Self::try_from(message).map_err(D::Error::custom)
    }
}

impl Serialize for Deposit {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        codec::deposit_to_json(&pb::Deposit::from(self))
            .map_err(S::Error::custom)?
            .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Deposit {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        let message = codec::deposit_from_json(&value).map_err(D::Error::custom)?;
        Self::try_from(message).map_err(D::Error::custom)
    }
}

impl Serialize for Transfer {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        codec::wallet_transfer_to_json(&pb::WalletTransfer::from(self))
            .map_err(S::Error::custom)?
            .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Transfer {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        let message = codec::wallet_transfer_from_json(&value).map_err(D::Error::custom)?;
        Self::try_from(message).map_err(D::Error::custom)
    }
}

impl Serialize for Conversion {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        codec::conversion_to_json(&pb::Conversion::from(self))
            .map_err(S::Error::custom)?
            .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Conversion {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        let message = codec::conversion_from_json(&value).map_err(D::Error::custom)?;
        Self::try_from(message).map_err(D::Error::custom)
    }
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

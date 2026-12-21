//! Events turned into the email each one deserves.

use uuid::Uuid;

use payments_shared::{
    events::{self, transfer as transfer_events, wallet as wallet_events},
    money::format_minor_units,
    platform::errors::{AppError, ErrorCode},
};

/// An email to one user, about one event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub event_id: Uuid,
    pub user_id: Uuid,
    /// The user's address, from `Users`.
    pub to: String,
    pub subject: String,
    pub body: String,
}

/// A failure retries can't fix, like an event that doesn't decode, or a user
/// who doesn't exist.
pub fn permanent(error: impl std::fmt::Display) -> AppError {
    AppError::new(ErrorCode::Permanent, error.to_string())
}

/// A failure that might work on the next try.
pub fn transient(error: impl std::fmt::Display) -> AppError {
    AppError::new(ErrorCode::Transient, error.to_string())
}

pub fn is_permanent(error: &AppError) -> bool {
    error.error_code() == ErrorCode::Permanent
}

/// Writes the message an event deserves. Returns `None` for events we don't
/// tell anyone about.
pub fn compose(event: &events::Envelope) -> Result<Option<Message>, AppError> {
    let mut message = Message {
        event_id: event.id,
        user_id: Uuid::nil(),
        to: String::new(),
        subject: String::new(),
        body: String::new(),
    };
    match event.event_type.as_str() {
        transfer_events::COMPLETED | transfer_events::FAILED | transfer_events::REVIEW_REQUIRED => {
            let transfer: transfer_events::Transfer = serde_json::from_value(event.data.clone())
                .map_err(|error| permanent(format!("decode {}: {error}", event.event_type)))?;
            message.user_id = transfer.user_id;
            let amount = money(transfer.amount, transfer.currency.as_str())?;
            if event.event_type == transfer_events::COMPLETED {
                message.subject = format!("You sent {amount}");
                message.body = format!("Your transfer went through. Transfer ID: {}", transfer.id);
            } else if event.event_type == transfer_events::REVIEW_REQUIRED {
                message.subject = format!("Your transfer of {amount} is being reviewed");
                message.body =
                    "The money is set aside while we check it. We'll email you when it's decided."
                        .to_owned();
            } else {
                message.subject = format!("Your transfer of {amount} didn't go through");
                message.body = format!(
                    "Reason: {}. Nothing left your wallet.",
                    transfer.failure_reason
                );
            }
        }
        wallet_events::TRANSFER_COMPLETED => {
            let transfer: wallet_events::Transfer = serde_json::from_value(event.data.clone())
                .map_err(|error| permanent(format!("decode {}: {error}", event.event_type)))?;
            message.user_id = transfer.to.owner_id;
            message.subject = format!(
                "You received {}",
                money(transfer.amount, transfer.to.currency.as_str())?
            );
            message.body = "It's in your wallet, ready to spend.".to_owned();
        }
        _ => return Ok(None),
    }
    Ok(Some(message))
}

/// Formats minor units for people using the shared currency contract: 1500 USD
/// is 15.00 USD, 1500 JPY is 1500 JPY, and 1500 KWD is 1.500 KWD.
pub fn money(amount: i64, currency: &str) -> Result<String, AppError> {
    let formatted = format_minor_units(amount, currency)
        .map_err(|error| permanent(format!("format {currency}: {error}")))?;
    Ok(format!("{formatted} {currency}"))
}

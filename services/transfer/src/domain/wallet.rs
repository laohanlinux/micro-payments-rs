//! The wallet service, as the transfer saga and API see it.

use chrono::{DateTime, Utc};
use uuid::Uuid;

use payments_shared::{
    platform::{
        errors::{AppError, ErrorCode},
        request_context, rpc,
    },
    proto::generated::{services::HoldServiceClient, wallet::v1 as pb},
};

use crate::domain::model::{Transfer, rejection};

/// The small part of the wallet's HoldService the API needs to reject
/// obviously invalid transfers before they become saga rows.
#[rust_micro::async_trait]
pub trait WalletInfo: Send + Sync {
    async fn describe_wallet(&self, id: Uuid) -> Result<WalletDetails, AppError>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WalletDetails {
    pub owner_id: Uuid,
    pub currency: String,
    pub frozen: bool,
    pub created_at: DateTime<Utc>,
}

/// What the saga needs from the wallet service. Every step is idempotent: a
/// transfer's hold ID is its own ID.
#[rust_micro::async_trait]
pub trait Wallet: Send + Sync {
    async fn hold(&self, transfer: &Transfer) -> Result<(), AppError>;
    async fn capture(&self, transfer: &Transfer) -> Result<(), AppError>;
    async fn release(&self, transfer: &Transfer) -> Result<(), AppError>;
}

/// The wallet service's HoldService, as a `Wallet` and `WalletInfo`.
#[derive(Clone)]
pub struct HoldServiceWallet {
    client: HoldServiceClient,
}

impl HoldServiceWallet {
    pub fn new(client: HoldServiceClient) -> Self {
        Self { client }
    }
}

fn call_context() -> rust_micro::Context {
    let mut ctx = rust_micro::Context::new(rust_micro::util::unique_id(""));
    if let Some(current) = request_context::current() {
        if !current.request_id.is_empty() {
            ctx.set_value("x-request-id", current.request_id);
        }
        if let Some(trace) = current.trace {
            ctx.set_value("traceparent", trace.traceparent());
        }
    }
    ctx
}

/// Turns the wallet's final answers into rejections.
pub fn classify_wallet_error(error: AppError) -> AppError {
    match error.status() {
        404 => rejection("wallet_not_found"),
        409 => rejection("failed_precondition"),
        422 => match error.error_code() {
            ErrorCode::InvalidInput => rejection("invalid_request"),
            ErrorCode::InsufficientFunds => rejection("insufficient_funds"),
            ErrorCode::WalletFrozen => rejection("wallet_frozen"),
            ErrorCode::HoldSettled => rejection("hold_settled"),
            ErrorCode::CurrencyMismatch => rejection("currency_mismatch"),
            ErrorCode::WalletRequired => rejection("wallet_required"),
            _ => rejection("failed_precondition"),
        },
        _ => AppError::internal(std::io::Error::other(error.to_string())),
    }
}

#[rust_micro::async_trait]
impl Wallet for HoldServiceWallet {
    async fn hold(&self, transfer: &Transfer) -> Result<(), AppError> {
        let request = pb::HoldRequest {
            hold_id: transfer.id.to_string(),
            owner_id: transfer.user_id.to_string(),
            wallet_id: transfer.from.to_string(),
            amount: Some(pb::Money {
                amount_minor: transfer.amount,
                currency: transfer.currency.clone(),
            }),
        };
        rpc::check(self.client.hold(&call_context(), &request).await)
            .map(|_| ())
            .map_err(classify_wallet_error)
    }

    async fn capture(&self, transfer: &Transfer) -> Result<(), AppError> {
        let request = pb::CaptureRequest {
            hold_id: transfer.id.to_string(),
            to_wallet_id: transfer.to.to_string(),
        };
        rpc::check(self.client.capture(&call_context(), &request).await)
            .map(|_| ())
            .map_err(classify_wallet_error)
    }

    async fn release(&self, transfer: &Transfer) -> Result<(), AppError> {
        let request = pb::ReleaseRequest {
            hold_id: transfer.id.to_string(),
        };
        rpc::check(self.client.release(&call_context(), &request).await)
            .map(|_| ())
            .map_err(classify_wallet_error)
    }
}

#[rust_micro::async_trait]
impl WalletInfo for HoldServiceWallet {
    async fn describe_wallet(&self, id: Uuid) -> Result<WalletDetails, AppError> {
        let response = rpc::check(
            self.client
                .describe_wallet(
                    &call_context(),
                    &pb::DescribeWalletRequest {
                        wallet_id: id.to_string(),
                    },
                )
                .await,
        )
        .map_err(classify_wallet_error)?;
        let wallet = response
            .wallet
            .ok_or_else(|| AppError::internal(std::io::Error::other("wallet is missing")))?;
        let owner_id = Uuid::parse_str(&wallet.owner_id).unwrap_or_default();
        let created_at = wallet
            .create_time
            .and_then(|time| {
                DateTime::from_timestamp(time.seconds, u32::try_from(time.nanos).unwrap_or(0))
            })
            .unwrap_or_else(|| DateTime::<Utc>::from_timestamp(0, 0).unwrap_or_default());
        Ok(WalletDetails {
            owner_id,
            currency: wallet.currency,
            frozen: wallet.frozen,
            created_at,
        })
    }
}

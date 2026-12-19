//! Transport handlers: map rust-micro RPC and ops HTTP requests to the wallet
//! domain.

mod common;

pub mod hold_service;
pub mod ops;
pub mod wallet_service;

pub mod pb {
    pub use micro_payments_rs::proto::generated::wallet::v1::*;
}

pub use hold_service::HoldServiceClient;
pub use wallet_service::WalletServiceClient;

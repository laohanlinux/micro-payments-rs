//! Transport handlers: map rust-micro RPC requests to transfer's domain.

mod common;

pub mod transfer_service;

pub mod pb {
    pub use micro_payments_rs::proto::generated::transfer::v1::*;
}

pub use transfer_service::TransferServiceClient;

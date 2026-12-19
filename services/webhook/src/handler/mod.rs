//! Transport handlers: map rust-micro RPC requests to webhook's domain.

mod common;

pub mod webhook_service;

pub mod pb {
    pub use micro_payments_rs::proto::generated::webhook::v1::*;
}

pub use webhook_service::WebhookServiceClient;

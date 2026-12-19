//! Transport handlers: map rust-micro RPC requests to webhook's domain.

mod common;

pub mod webhook_service;

pub mod pb {
    pub use payments_shared::proto::generated::webhook::v1::*;
}

pub use webhook_service::WebhookServiceClient;

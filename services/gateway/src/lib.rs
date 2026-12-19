//! Gateway service: the payments API's front door.

pub mod auth;
pub mod config;
pub mod cors;
pub mod errors;
pub mod ratelimit;
pub mod router;
pub mod server;
pub mod transfer;
pub mod wallet;
pub mod webhook;

pub use config::Config;
pub use errors::from_rpc;
pub use ratelimit::Limiter;
pub use router::{
    AUTH_TIMEOUT, GatewayConfig, REPORT_TIMEOUT, TRANSFER_TIMEOUT, WALLET_TIMEOUT, WEBHOOK_TIMEOUT,
    new,
};

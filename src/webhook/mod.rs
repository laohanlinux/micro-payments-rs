//! Webhook service: signed, retried, logged deliveries of our events.

pub mod api;
pub mod client;
pub mod config;
pub mod fanout;
pub mod receiver;
pub mod signature;
pub mod worker;

pub use api::{API, EVENT_TYPES};
pub use client::{check_addr, check_url, new_client};
pub use config::Config;
pub use fanout::{FanOut, Payload};
pub use signature::{SignatureError, new_secret, sign, verify};
pub use worker::{DEFAULT_SCHEDULE, Worker};

/// Forward-only migrations for the webhook database.
pub const MIGRATIONS: &[crate::db::Migration] = crate::db::migrations::WEBHOOK;

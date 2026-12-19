//! The webhook service: signed, retried, logged deliveries of our events, and
//! their API.

pub mod config;
pub mod dao;
pub mod domain;
pub mod handler;
pub mod receiver;
pub mod server;

pub use config::Config;
pub use domain::{
    BATCH_SIZE, DEFAULT_SCHEDULE, EVENT_TYPES, FanOut, Payload, Service, SignatureError, Worker,
    check_addr, check_url, delivery_not_found, endpoint_not_found, new_client, new_secret, sign,
    verify,
};
pub use domain::{client, signature};

/// Forward-only migrations for the webhook database.
pub const MIGRATIONS: &[micro_payments_rs::db::Migration] =
    micro_payments_rs::db::migrations::WEBHOOK;

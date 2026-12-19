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

use payments_shared::db::Migration;

/// Forward-only migrations for the webhook database.
pub const MIGRATIONS: &[Migration] = &[Migration {
    version: 1,
    name: "webhooks",
    up: include_str!("../db/migrations/000001_webhooks.up.sql"),
    down: include_str!("../db/migrations/000001_webhooks.down.sql"),
}];

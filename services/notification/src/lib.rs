//! The notification service: turns events into emails and sends each one once.

pub mod config;
pub mod dao;
pub mod domain;
pub mod server;

pub use config::Config;
pub use domain::{
    AuthRpcUsers, CachedUsers, ConsumeHandle, Message, Notifier, Sender, Smtp, Store, Users,
    compose, connect_nats, is_permanent, money, permanent, transient,
};

/// Forward-only migrations for the notification database.
pub const MIGRATIONS: &[micro_payments_rs::db::Migration] =
    micro_payments_rs::db::migrations::NOTIFICATION;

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

use payments_shared::db::Migration;

/// Forward-only migrations for the notification database.
pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "notifications",
        up: include_str!("../db/migrations/000001_notifications.up.sql"),
        down: include_str!("../db/migrations/000001_notifications.down.sql"),
    },
    Migration {
        version: 2,
        name: "delivery_state",
        up: include_str!("../db/migrations/000002_delivery_state.up.sql"),
        down: include_str!("../db/migrations/000002_delivery_state.down.sql"),
    },
];

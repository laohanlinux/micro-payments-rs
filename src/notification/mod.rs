//! Notification service: turns events into emails and sends each one once.

pub mod cache;
pub mod config;
pub mod consume;
pub mod message;
pub mod notifier;
pub mod sender;
pub mod store;
pub mod users;

pub use cache::CachedUsers;
pub use config::Config;
pub use consume::{ConsumeHandle, connect_nats};
pub use message::{Message, compose, is_permanent, money, permanent, transient};
pub use notifier::Notifier;
pub use sender::{Sender, Smtp};
pub use store::Store;
pub use users::{AuthRpcUsers, AuthUsers, Users};

/// Forward-only migrations for the notification database.
pub const MIGRATIONS: &[crate::db::Migration] = crate::db::migrations::NOTIFICATION;

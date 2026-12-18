//! Embedded PostgreSQL migrations and typed queries for the payments services.
//!
//! The SQL assets under `db/` mirror the Go `payments/db` tree. Each service
//! gets a migration catalog plus a typed query module backed by `sqlx`.

pub mod auth;
pub mod migrations;
pub mod notification;
pub mod transfer;
pub mod wallet;
pub mod webhook;

pub use auth::Queries as AuthQueries;
pub use migrations::{MigrateError, Migration, Service};
pub use notification::Queries as NotificationQueries;
pub use transfer::Queries as TransferQueries;
pub use wallet::Queries as WalletQueries;
pub use webhook::Queries as WebhookQueries;

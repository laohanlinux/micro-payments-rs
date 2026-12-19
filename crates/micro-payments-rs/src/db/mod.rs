//! Embedded PostgreSQL migrations and typed queries for the payments services.
//!
//! The SQL assets under `db/` mirror the Go `payments/db` tree. Each service
//! gets a migration catalog plus a typed query module backed by `sqlx`.

pub mod migrations;
pub mod notification;

pub use migrations::{MigrateError, Migration, Service};
pub use notification::Queries as NotificationQueries;

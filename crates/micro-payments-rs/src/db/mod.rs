//! Embedded PostgreSQL migrations and typed queries for the payments services.
//!
//! The SQL assets under `db/` mirror the Go `payments/db` tree. Each service
//! gets a migration catalog plus a typed query module backed by `sqlx`.

pub mod migrations;

pub use migrations::{MigrateError, Migration, Service};

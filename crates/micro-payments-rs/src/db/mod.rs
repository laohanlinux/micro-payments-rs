//! Embedded PostgreSQL migrations for the payments services.
//!
//! The SQL assets under `db/` mirror the Go `payments/db` tree. Each service
//! owns its typed DAO modules and shares this migration catalog and runner.

pub mod migrations;

pub use migrations::{MigrateError, Migration, Service};

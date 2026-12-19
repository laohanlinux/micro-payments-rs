//! Embedded PostgreSQL migrations for the payments services.
//!
//! The migration SQL under `db/<service>/migrations` is embedded here. Each
//! service owns its typed DAO modules and shares this migration catalog and
//! runner.

pub mod migrations;

pub use migrations::{MigrateError, Migration, Service};

//! PostgreSQL migration runner for the payments services.
//!
//! Each service owns its forward-only migration SQL under
//! `services/<name>/db/migrations`; this module embeds the runner that keeps
//! golang-migrate's `schema_migrations` table and locking behavior.

pub mod migrations;

pub use migrations::{MigrateError, Migration};

//! The auth service: users, password hashing, access tokens, and rotating
//! refresh-token families.

pub mod cli;
pub mod config;
pub mod dao;
pub mod domain;
pub mod handler;
pub mod server;

pub use config::Config;
pub use domain::{
    ManagedUser, Service, Signer, TokenError, Tokens, User, UserPage, email_taken,
    invalid_credentials, invalid_refresh_token, user_not_found,
};

use payments_shared::db::Migration;

/// Forward-only migrations for the auth database.
pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "users",
        up: include_str!("../db/migrations/000001_users.up.sql"),
        down: include_str!("../db/migrations/000001_users.down.sql"),
    },
    Migration {
        version: 2,
        name: "refresh_tokens",
        up: include_str!("../db/migrations/000002_refresh_tokens.up.sql"),
        down: include_str!("../db/migrations/000002_refresh_tokens.down.sql"),
    },
    Migration {
        version: 3,
        name: "roles",
        up: include_str!("../db/migrations/000003_roles.up.sql"),
        down: include_str!("../db/migrations/000003_roles.down.sql"),
    },
    Migration {
        version: 4,
        name: "admin_roles",
        up: include_str!("../db/migrations/000004_admin_roles.up.sql"),
        down: include_str!("../db/migrations/000004_admin_roles.down.sql"),
    },
    Migration {
        version: 5,
        name: "audit_query",
        up: include_str!("../db/migrations/000005_audit_query.up.sql"),
        down: include_str!("../db/migrations/000005_audit_query.down.sql"),
    },
];

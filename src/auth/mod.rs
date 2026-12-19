//! Auth service: users, password hashing, access tokens, and rotating
//! refresh-token families.

pub mod config;
pub mod http;
pub mod password;
pub mod rpc;
pub mod service;
pub mod tokens;

pub use config::Config;
pub use service::{
    Service, Tokens, User, email_taken, invalid_credentials, invalid_refresh_token, user_not_found,
};
pub use tokens::{Signer, TokenError};

/// Forward-only migrations for the auth database.
pub const MIGRATIONS: &[crate::db::Migration] = crate::db::migrations::AUTH;

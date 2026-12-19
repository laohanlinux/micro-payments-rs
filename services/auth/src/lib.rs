//! The auth service: users, password hashing, access tokens, and rotating
//! refresh-token families.

pub mod config;
pub mod grpc;
pub mod password;
pub mod rpc;
pub mod server;
pub mod service;
pub mod tokens;

pub use config::Config;
pub use service::{
    Service, Tokens, User, email_taken, invalid_credentials, invalid_refresh_token, user_not_found,
};
pub use tokens::{Signer, TokenError};

/// Forward-only migrations for the auth database.
pub const MIGRATIONS: &[micro_payments_rs::db::Migration] = micro_payments_rs::db::migrations::AUTH;

//! The auth service: users, password hashing, access tokens, and rotating
//! refresh-token families.

pub mod config;
pub mod dao;
pub mod domain;
pub mod handler;
pub mod server;

pub use config::Config;
pub use domain::{
    Service, Signer, TokenError, Tokens, User, email_taken, invalid_credentials,
    invalid_refresh_token, user_not_found,
};

/// Forward-only migrations for the auth database.
pub const MIGRATIONS: &[micro_payments_rs::db::Migration] = micro_payments_rs::db::migrations::AUTH;

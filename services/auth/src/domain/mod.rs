//! Auth's domain: users, credentials, tokens, and session rotation.

pub mod audit;
pub mod cursor;
pub mod password;
pub mod roles;
pub mod service;
pub mod tokens;

pub use service::{
    ManagedUser, Service, User, UserPage, email_taken, invalid_credentials, invalid_refresh_token,
    user_not_found,
};
pub use tokens::{Signer, TokenError, Tokens};

//! Transport handlers: map rust-micro RPC requests to auth's domain.

pub mod auth_service;
pub mod get_user;

pub use auth_service::AuthServiceClient;

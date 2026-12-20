//! The admin API for internal operations and risk review.

pub mod app;
pub mod audit;
pub mod config;
pub mod cookies;
pub mod errors;
pub mod health;
pub mod middleware;
pub mod reviews;
pub mod server;
pub mod session;
pub mod static_files;
pub mod transfers;
pub mod users;

pub use config::Config;

use std::path::PathBuf;

use axum::Router;
use payments_shared::{
    platform::authn::Verifier,
    proto::generated::services::{AuthServiceClient, TransferServiceClient},
};

/// What the admin HTTP API needs: upstream clients, token checks, and browser
/// security settings.
#[derive(Clone)]
pub struct AdminConfig {
    pub auth: Option<AuthServiceClient>,
    pub transfer: Option<TransferServiceClient>,
    pub verifier: Option<Verifier>,
    pub public_origin: String,
    pub cookie_secure: bool,
    pub trust_proxy: bool,
    pub login_limit: i64,
    pub web_dir: PathBuf,
}

impl Default for AdminConfig {
    fn default() -> Self {
        Self {
            auth: None,
            transfer: None,
            verifier: None,
            public_origin: "http://localhost:5173".to_owned(),
            cookie_secure: false,
            trust_proxy: false,
            login_limit: 10,
            web_dir: PathBuf::from("web/admin/dist"),
        }
    }
}

/// Builds the admin router.
pub fn new(config: AdminConfig) -> Router {
    app::router(config)
}

//! Wires the admin HTTP API, security middleware, and static frontend.

use std::sync::Arc;

use axum::{
    Router,
    middleware::from_fn,
    routing::{get, post, put},
};
use payments_shared::platform::{
    errors::AppError,
    http::{access_log, error_response, recover, request_context},
};
use tower::ServiceBuilder;

use crate::{
    AdminConfig, audit, middleware as security, reviews, session, static_files, transfers, users,
};

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<AdminConfig>,
    pub limiter: security::LoginLimiter,
}

impl AppState {
    pub fn new(config: AdminConfig) -> Self {
        let limiter = security::LoginLimiter::new(config.login_limit);
        Self {
            config: Arc::new(config),
            limiter,
        }
    }
}

pub fn router(config: AdminConfig) -> Router {
    let state = AppState::new(config);
    let api = Router::new()
        .route("/session", post(session::login).get(session::current))
        .route("/session/refresh", post(session::refresh))
        .route("/session/logout", post(session::logout))
        .route("/reviews", get(reviews::list))
        .route("/reviews/{id}", get(reviews::detail))
        .route("/reviews/{id}/approve", post(reviews::approve))
        .route("/reviews/{id}/reject", post(reviews::reject))
        .route("/transfers", get(transfers::list))
        .route("/audit", get(audit::list))
        .route("/users", get(users::list))
        .route("/users/{id}/roles", put(users::set_roles))
        .fallback(|| async { error_response(&AppError::not_found().context("route"), None) })
        .layer(from_fn(security::no_store));

    Router::new()
        .nest("/api", api)
        .fallback(static_files::serve)
        .with_state(state)
        .layer(
            ServiceBuilder::new()
                .layer(from_fn(security::secure_headers))
                .layer(from_fn(request_context))
                .layer(from_fn(access_log))
                .layer(from_fn(recover)),
        )
}

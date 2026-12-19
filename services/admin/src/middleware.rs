//! HTTP security plumbing: login throttling, origin checks, headers, and body limits.

use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    body::{Body, to_bytes},
    extract::{ConnectInfo, Request},
    http::{HeaderMap, HeaderValue, header},
    middleware::Next,
    response::Response,
};
use payments_shared::platform::errors::AppError;

/// Request bodies for admin actions are tiny.
pub const BODY_LIMIT: usize = 64 * 1024;

#[derive(Clone)]
pub struct LoginLimiter {
    limit: i64,
    window: Duration,
    entries: Arc<Mutex<HashMap<String, (Instant, i64)>>>,
}

impl LoginLimiter {
    pub fn new(limit: i64) -> Self {
        Self {
            limit,
            window: Duration::from_secs(60),
            entries: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn check(&self, key: &str) -> Result<(), AppError> {
        let now = Instant::now();
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if entries.len() > 4096 {
            entries.retain(|_, (started, _)| now.duration_since(*started) < self.window);
        }
        let entry = entries.entry(key.to_owned()).or_insert((now, 0));
        if now.duration_since(entry.0) >= self.window {
            *entry = (now, 0);
        }
        if entry.1 >= self.limit {
            return Err(AppError::request(
                429,
                "rate_limited",
                "too many login attempts, try again later",
            ));
        }
        entry.1 += 1;
        Ok(())
    }
}

/// The client address for login limiting. Forwarded headers are trusted only
/// when `trust_proxy` is set.
pub fn client_ip(
    headers: &HeaderMap,
    connect: Option<&ConnectInfo<SocketAddr>>,
    trust_proxy: bool,
) -> String {
    if trust_proxy
        && let Some(forwarded) = headers
            .get("x-forwarded-for")
            .and_then(|value| value.to_str().ok())
        && let Some(first) = forwarded.split(',').next()
        && !first.trim().is_empty()
    {
        return first.trim().to_owned();
    }
    connect
        .map(|info| info.0.ip().to_string())
        .unwrap_or_else(|| "unknown".to_owned())
}

pub async fn read_body(body: Body) -> Result<axum::body::Bytes, AppError> {
    to_bytes(body, BODY_LIMIT)
        .await
        .map_err(|_| AppError::request(413, "body_too_large", "request body too large"))
}

pub async fn secure_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(
        header::HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::HeaderName::from_static("x-frame-options"),
        HeaderValue::from_static("DENY"),
    );
    headers.insert(
        header::HeaderName::from_static("referrer-policy"),
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::HeaderName::from_static("strict-transport-security"),
        HeaderValue::from_static("max-age=63072000; includeSubDomains"),
    );
    headers.insert(
        header::HeaderName::from_static("content-security-policy"),
        HeaderValue::from_static(
            "default-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; script-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
        ),
    );
    response
}

/// Every admin API response, including errors, is private and uncached.
pub async fn no_store(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

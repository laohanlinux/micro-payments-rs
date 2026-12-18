//! The other side of our webhooks: a small server, like a merchant would run,
//! that verifies every delivery, and handles each event once.

use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
};

use axum::{
    Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use chrono::Utc;
use serde::Deserialize;

use crate::webhook::signature;

struct Receiver {
    secret: String,
    seen: Mutex<HashSet<String>>,
}

#[derive(Deserialize, Default)]
struct Event {
    #[serde(rename = "type", default)]
    event_type: String,
    #[serde(default)]
    data: Data,
}

#[derive(Deserialize, Default)]
struct Data {
    #[serde(default)]
    amount: i64,
    #[serde(default)]
    currency: String,
}

/// A receiver that verifies deliveries signed with `secret` and remembers
/// which event IDs it already handled.
pub fn router(secret: impl Into<String>) -> Router {
    let receiver = Arc::new(Receiver {
        secret: secret.into(),
        seen: Mutex::new(HashSet::new()),
    });
    Router::new()
        .route("/webhooks", post(handle))
        .with_state(receiver)
}

async fn handle(
    State(receiver): State<Arc<Receiver>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if body.len() > 1 << 20 {
        return (StatusCode::PAYLOAD_TOO_LARGE, "body too large").into_response();
    }
    // First, before decoding anything, or trusting a single byte of it.
    if let Err(error) = signature::verify(&headers, &receiver.secret, &body, Utc::now()) {
        tracing::warn!(%error, "rejected webhook");
        return (StatusCode::UNAUTHORIZED, "invalid signature").into_response();
    }
    let id = headers
        .get(signature::HEADER_ID)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_owned();
    {
        let mut seen = receiver.seen.lock().unwrap_or_else(|e| e.into_inner());
        if !seen.insert(id.clone()) {
            tracing::info!(%id, "duplicate event: already handled, skipping");
            return StatusCode::NO_CONTENT.into_response();
        }
    }
    let event: Event = serde_json::from_slice(&body).unwrap_or_default();
    tracing::info!(
        %id,
        event_type = %event.event_type,
        amount = event.data.amount,
        currency = %event.data.currency,
        "verified webhook"
    );
    StatusCode::NO_CONTENT.into_response()
}

#[allow(dead_code)]
fn _assert_content_type() {
    let _ = header::CONTENT_TYPE;
}

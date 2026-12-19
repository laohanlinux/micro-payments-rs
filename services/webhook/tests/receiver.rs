//! The example merchant-side webhook receiver: verifies signatures and
//! handles each event once.

use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use serde_json::json;
use tower::ServiceExt as _;
use uuid::Uuid;
use webhook::{self, signature};

#[tokio::test]
async fn webhook_receiver_verifies_deduplicates_and_rejects() {
    let secret = webhook::new_secret();
    let app = webhook::receiver::router(secret.clone());
    let body = serde_json::to_vec(&json!({
        "id": Uuid::new_v4(),
        "type": "transfer.completed.v1",
        "data": {"amount": 1250, "currency": "USD"},
    }))
    .unwrap();

    let signed = |id: &str, body: &[u8]| {
        let mut headers = axum::http::HeaderMap::new();
        signature::sign(&mut headers, &secret, id, chrono::Utc::now(), body).unwrap();
        headers
    };

    let headers = signed("evt-1", &body);
    let mut request = Request::post("/webhooks")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.clone()))
        .unwrap();
    request.headers_mut().extend(headers.clone());
    let first = app.clone().oneshot(request).await.unwrap();
    assert_eq!(first.status(), StatusCode::NO_CONTENT);

    // Same ID again: acknowledged, but not handled twice.
    let mut request = Request::post("/webhooks")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.clone()))
        .unwrap();
    request.headers_mut().extend(headers);
    let duplicate = app.clone().oneshot(request).await.unwrap();
    assert_eq!(duplicate.status(), StatusCode::NO_CONTENT);

    // Invalid signature.
    let mut headers = axum::http::HeaderMap::new();
    signature::sign(
        &mut headers,
        &webhook::new_secret(),
        "evt-2",
        chrono::Utc::now(),
        &body,
    )
    .unwrap();
    let mut request = Request::post("/webhooks")
        .body(Body::from(body.clone()))
        .unwrap();
    request.headers_mut().extend(headers);
    let rejected = app.clone().oneshot(request).await.unwrap();
    assert_eq!(rejected.status(), StatusCode::UNAUTHORIZED);

    // Too large.
    let big = vec![b'x'; (1 << 20) + 1];
    let request = Request::post("/webhooks").body(Body::from(big)).unwrap();
    let large = app.oneshot(request).await.unwrap();
    assert_eq!(large.status(), StatusCode::PAYLOAD_TOO_LARGE);
}

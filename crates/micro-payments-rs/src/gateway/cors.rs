//! CORS for browser apps: allow listed origins, and answer preflights.

use std::sync::Arc;

use axum::{
    body::Body,
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::Next,
    response::Response,
};

const EXPOSE_HEADERS: &str =
    "X-Request-ID, Retry-After, X-RateLimit-Limit, X-RateLimit-Remaining, Idempotent-Replayed";
const ALLOW_METHODS: &str = "GET, POST, DELETE";
const ALLOW_HEADERS: &str = "Authorization, Content-Type, Idempotency-Key, X-Request-ID";

#[derive(Clone)]
pub struct CorsState {
    pub origins: Arc<Vec<String>>,
}

pub async fn middleware(State(state): State<CorsState>, request: Request, next: Next) -> Response {
    let origin = request
        .headers()
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let allowed = !origin.is_empty() && state.origins.iter().any(|item| item == &origin);
    let preflight = request.method() == Method::OPTIONS
        && request
            .headers()
            .get("access-control-request-method")
            .is_some_and(|value| !value.is_empty());

    if preflight {
        let mut response = Response::builder()
            .status(StatusCode::NO_CONTENT)
            .body(Body::empty())
            .expect("a valid response");
        apply_cors(response.headers_mut(), &origin, allowed);
        if allowed {
            let headers = response.headers_mut();
            headers.insert(
                "Access-Control-Allow-Methods",
                HeaderValue::from_static(ALLOW_METHODS),
            );
            headers.insert(
                "Access-Control-Allow-Headers",
                HeaderValue::from_static(ALLOW_HEADERS),
            );
            headers.insert("Access-Control-Max-Age", HeaderValue::from_static("600"));
        }
        return response;
    }

    let mut response = next.run(request).await;
    apply_cors(response.headers_mut(), &origin, allowed);
    response
}

fn apply_cors(headers: &mut HeaderMap, origin: &str, allowed: bool) {
    headers.append(header::VARY, HeaderValue::from_static("Origin"));
    if allowed {
        if let Ok(value) = HeaderValue::from_str(origin) {
            headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, value);
        }
        headers.insert(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            HeaderValue::from_static(EXPOSE_HEADERS),
        );
    }
}

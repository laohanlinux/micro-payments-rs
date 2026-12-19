//! Gateway coverage: config, error mapping, CORS, rate limits, and proxying.

use std::{
    collections::BTreeMap,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicI32, Ordering},
    },
    time::Duration,
};

use axum::{
    Router,
    body::Body,
    extract::ConnectInfo,
    http::{Request, StatusCode, header},
    response::Response,
    routing::any,
};
use base64::Engine as _;
use chrono::Utc;
use http_body_util::BodyExt;
use micro_payments_rs::{
    auth::tokens::Signer,
    gateway::{self, GatewayConfig, Limiter, from_rpc, ratelimit},
    platform::{authn::Verifier, config::Env, errors::AppError},
};
use serde_json::{Value, json};
use tower::ServiceExt as _;
use uuid::Uuid;

// ---------- config ----------

#[test]
fn config_has_the_go_defaults() {
    let vars = BTreeMap::from([(
        "GATEWAY_AUTH_PUBLIC_KEY_FILE".to_owned(),
        "key.pem".to_owned(),
    )]);
    let mut env = Env::new(|key: &str| vars.get(key).cloned());
    let config = gateway::config::load(&mut env).unwrap();
    assert_eq!(config.http_addr, ":8080");
    assert_eq!(config.metrics_addr, ":9080");
    assert_eq!(config.wallet_addr, "dns:///localhost:9081");
    assert_eq!(config.redis_url, "redis://localhost:6379/0");
    assert_eq!(config.ip_limit, 20);
    assert_eq!(config.user_limit, 120);
    assert_eq!(config.origins, ["http://localhost:5173"]);
    assert!(!config.trust_proxy);
    assert_eq!(config.auth_url.as_str(), "http://localhost:8082/");
    assert_eq!(config.transfer_url.as_str(), "http://localhost:8083/");
    assert_eq!(config.webhook_url.as_str(), "http://localhost:8085/");
    assert_eq!(config.wallet_url.as_str(), "http://localhost:8081/");
    assert_eq!(config.tls_dir, "secrets/tls/gateway");
    assert_eq!(config.internal_addr, ":9088");
}

#[test]
fn config_reports_every_invalid_value() {
    let vars = BTreeMap::from([
        (
            "GATEWAY_AUTH_PUBLIC_KEY_FILE".to_owned(),
            "key.pem".to_owned(),
        ),
        ("GATEWAY_IP_LIMIT".to_owned(), "0".to_owned()),
        ("GATEWAY_USER_LIMIT".to_owned(), "-1".to_owned()),
        ("GATEWAY_AUTH_URL".to_owned(), "not a url".to_owned()),
        ("LOG_LEVEL".to_owned(), "verbose".to_owned()),
    ]);
    let mut env = Env::new(|key: &str| vars.get(key).cloned());
    let error = match gateway::config::load(&mut env) {
        Ok(_) => panic!("the configuration should be refused"),
        Err(error) => error,
    };
    let message = error.to_string();
    for key in [
        "GATEWAY_IP_LIMIT, GATEWAY_USER_LIMIT:",
        "GATEWAY_AUTH_URL:",
        "LOG_LEVEL:",
    ] {
        assert!(message.contains(key), "{message:?} misses {key}");
    }
}

// ---------- errors ----------

#[test]
fn service_errors_map_to_http_contracts() {
    let cases = [
        (
            rust_micro::Error::with_code("wallet", 422, "invalid input: amount"),
            422,
            "invalid_input",
        ),
        (
            rust_micro::Error::with_code("wallet", 422, "wallet 1: insufficient funds"),
            422,
            "insufficient_funds",
        ),
        (
            rust_micro::Error::with_code(
                "wallet",
                422,
                "quote 1: quote expired: ask for a new one",
            ),
            422,
            "quote_expired",
        ),
        (
            rust_micro::Error::with_code("wallet", 404, "wallet not found"),
            404,
            "not_found",
        ),
        (
            rust_micro::Error::with_code("wallet", 409, "conflict: hold 1 has different terms"),
            409,
            "conflict",
        ),
        (
            rust_micro::Error::with_code(
                "wallet",
                409,
                "a request with this Idempotency-Key is still in progress, retry later",
            ),
            409,
            "request_in_progress",
        ),
        (
            rust_micro::Error::with_code("wallet", 401, "unauthenticated: bad token"),
            401,
            "unauthenticated",
        ),
        (
            rust_micro::Error::with_code("wallet", 403, "forbidden"),
            403,
            "forbidden",
        ),
        (
            rust_micro::Error::with_code("wallet", 503, "down"),
            502,
            "upstream_unavailable",
        ),
        (
            rust_micro::Error::with_code("wallet", 504, "slow"),
            504,
            "upstream_timeout",
        ),
        (
            rust_micro::Error::with_code("wallet", 500, "boom"),
            500,
            "internal",
        ),
    ];
    for (error, status, code) in cases {
        let mapped = from_rpc(error);
        assert_eq!(mapped.status(), status, "{code}");
        assert_eq!(mapped.code(), code);
    }
    let mapped = from_rpc(rust_micro::Error::with_code(
        "wallet",
        422,
        "invalid input: amount",
    ));
    assert_eq!(mapped.fields().unwrap()["amount"], "is invalid");
}

// ---------- CORS and headers ----------

#[tokio::test]
async fn cors_answers_preflight_and_sets_secure_headers() {
    let gateway = gateway::new(GatewayConfig {
        origins: vec!["https://app.example".to_owned()],
        ..Default::default()
    });
    let preflight = gateway
        .clone()
        .oneshot(
            Request::builder()
                .method("OPTIONS")
                .uri("/v1/webhooks/endpoints/1")
                .header(header::ORIGIN, "https://app.example")
                .header("access-control-request-method", "DELETE")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(preflight.status(), StatusCode::NO_CONTENT);
    let methods = preflight
        .headers()
        .get("access-control-allow-methods")
        .unwrap()
        .to_str()
        .unwrap();
    assert!(methods.contains("DELETE"), "{methods}");
    assert_eq!(
        preflight
            .headers()
            .get("access-control-allow-origin")
            .unwrap(),
        "https://app.example"
    );
    assert_eq!(
        preflight.headers().get("x-content-type-options").unwrap(),
        "nosniff"
    );

    let denied = gateway
        .oneshot(
            Request::builder()
                .method("OPTIONS")
                .uri("/v1/webhooks/endpoints/1")
                .header(header::ORIGIN, "https://evil.example")
                .header("access-control-request-method", "DELETE")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::NO_CONTENT);
    assert!(
        denied
            .headers()
            .get("access-control-allow-origin")
            .is_none()
    );
}

// ---------- client IP ----------

#[test]
fn client_ip_key_matches_the_go_rules() {
    let cases = [
        ("203.0.113.7:51234", "", false, "ip:203.0.113.7"),
        ("10.0.0.2:443", "203.0.113.7", false, "ip:10.0.0.2"),
        (
            "10.0.0.2:443",
            "203.0.113.7, 10.0.0.2",
            true,
            "ip:203.0.113.7",
        ),
        ("10.0.0.2:443", "", true, "ip:10.0.0.2"),
    ];
    for (remote, forwarded, trust_proxy, expected) in cases {
        let mut request = Request::builder().uri("/").body(Body::empty()).unwrap();
        request
            .extensions_mut()
            .insert(ConnectInfo(remote.parse::<SocketAddr>().unwrap()));
        if !forwarded.is_empty() {
            request
                .headers_mut()
                .insert("x-forwarded-for", forwarded.parse().unwrap());
        }
        let key = ratelimit::client_ip_key(trust_proxy)(&request);
        assert_eq!(key, expected, "{remote} {forwarded} {trust_proxy}");
    }
}

// ---------- limiter ----------

async fn redis_limiter(limit: i64, period: Duration) -> Option<Limiter> {
    let url = std::env::var("MICRO_PAYMENTS_TEST_REDIS_URL").ok()?;
    let client = redis::Client::open(url).ok()?;
    let manager = client.get_connection_manager().await.ok()?;
    Some(Limiter::new(manager, limit, period))
}

#[tokio::test]
async fn limiter_allows_a_bucket_then_refuses_and_is_atomic() {
    let Some(limiter) = redis_limiter(3, Duration::from_secs(60)).await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_REDIS_URL is not set");
        return;
    };
    let key = Uuid::new_v4().to_string();
    for left in [2, 1, 0] {
        let decision = limiter.allow(&key).await.unwrap();
        assert!(decision.allowed);
        assert_eq!(decision.remaining, left);
    }
    let decision = limiter.allow(&key).await.unwrap();
    assert!(!decision.allowed);
    assert!(
        decision.retry_after >= Duration::from_secs(19)
            && decision.retry_after <= Duration::from_secs(20),
        "{:?}",
        decision.retry_after
    );
    assert!(
        limiter
            .allow(&format!("{key}-other"))
            .await
            .unwrap()
            .allowed
    );

    let atomic_limiter = redis_limiter(10, Duration::from_secs(3600)).await.unwrap();
    let key = Uuid::new_v4().to_string();
    let allowed = Arc::new(AtomicI32::new(0));
    let mut tasks = Vec::new();
    for _ in 0..50 {
        let limiter = &atomic_limiter;
        let key = key.clone();
        let allowed = allowed.clone();
        tasks.push(async move {
            if limiter.allow(&key).await.unwrap().allowed {
                allowed.fetch_add(1, Ordering::SeqCst);
            }
        });
    }
    futures_util::future::join_all(tasks).await;
    assert_eq!(allowed.load(Ordering::SeqCst), 10);
}

// ---------- proxy ----------

fn key_pem(seed: u8) -> Vec<u8> {
    let mut der = vec![
        0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04,
        0x20,
    ];
    der.extend(std::iter::repeat_n(seed, 32));
    let body = base64::engine::general_purpose::STANDARD.encode(der);
    format!("-----BEGIN PRIVATE KEY-----\n{body}\n-----END PRIVATE KEY-----\n").into_bytes()
}

fn signer() -> Signer {
    Signer::from_pem(&key_pem(9), Duration::from_secs(900)).unwrap()
}

fn verifier() -> Verifier {
    Verifier::from_public_key(signer().public_key()).unwrap()
}

fn token(user: Uuid) -> String {
    signer().issue(user, Utc::now(), &[]).unwrap()
}

async fn read_body(response: Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

#[tokio::test]
async fn proxy_forwards_request_id_and_client_address() {
    let upstream = Router::new().route(
        "/v1/auth/login",
        any(|headers: axum::http::HeaderMap| async move {
            let request_id = headers
                .get("x-request-id")
                .and_then(|value| value.to_str().ok())
                .unwrap_or("")
                .to_owned();
            let forwarded = headers
                .get("x-forwarded-for")
                .and_then(|value| value.to_str().ok())
                .unwrap_or("")
                .to_owned();
            (
                StatusCode::OK,
                [
                    ("got-request-id", request_id),
                    ("got-forwarded-for", forwarded),
                ],
            )
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, upstream).await.unwrap();
    });
    let gateway = gateway::new(GatewayConfig {
        auth_url: Some(format!("http://{addr}").parse().unwrap()),
        ..Default::default()
    });

    let mut request = Request::builder()
        .method("POST")
        .uri("/v1/auth/login")
        .header("x-request-id", "req-42")
        .header("x-forwarded-for", "6.6.6.6")
        .body(Body::empty())
        .unwrap();
    request.extensions_mut().insert(ConnectInfo(
        "203.0.113.7:51234".parse::<SocketAddr>().unwrap(),
    ));
    let response = gateway.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers().get("got-request-id").unwrap(), "req-42");
    assert_eq!(
        response.headers().get("got-forwarded-for").unwrap(),
        "203.0.113.7"
    );
    let ids: Vec<_> = response.headers().get_all("x-request-id").iter().collect();
    assert_eq!(ids.len(), 1);
    assert_eq!(ids[0], "req-42");
    assert_eq!(
        response.headers().get("x-content-type-options").unwrap(),
        "nosniff"
    );
    server.abort();
}

#[tokio::test]
async fn proxy_requires_auth_on_private_routes_and_limits_bodies() {
    let upstream = Router::new().route(
        "/v1/wallets/abc/entries",
        any(|headers: axum::http::HeaderMap| async move {
            let auth = headers
                .get(header::AUTHORIZATION)
                .and_then(|value| value.to_str().ok())
                .unwrap_or("");
            (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/json")],
                json!({"auth": auth, "entries": [], "next_cursor": ""}).to_string(),
            )
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, upstream).await.unwrap();
    });
    let gateway = gateway::new(GatewayConfig {
        wallet_api: Some(format!("http://{addr}").parse().unwrap()),
        verifier: Some(verifier()),
        ..Default::default()
    });
    let user = Uuid::new_v4();
    let auth_token = token(user);

    let anonymous = gateway
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/wallets/abc/entries?limit=2")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        anonymous.headers().get(header::WWW_AUTHENTICATE).unwrap(),
        "Bearer"
    );

    let entries = gateway
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/wallets/abc/entries?limit=2")
                .header(header::AUTHORIZATION, format!("Bearer {auth_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(entries.status(), StatusCode::OK);
    let body = read_body(entries).await;
    assert_eq!(body["entries"], json!([]));
    assert_eq!(body["auth"], format!("Bearer {auth_token}"));

    let oversized = gateway
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/auth/login")
                .body(Body::from(vec![b'x'; 65 * 1024]))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(oversized.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(
        read_body(oversized).await["error"]["code"],
        "body_too_large"
    );

    server.abort();
}

#[allow(dead_code)]
fn _assert_app_error(_: AppError) {}

//! Gateway coverage: config, error mapping, CORS, rate limits, and proxying.

mod common;
use common::Signer;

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
    gateway::{self, GatewayConfig, Limiter, from_rpc, ratelimit},
    platform::{authn::Verifier, config::Env, errors::AppError},
    proto::generated::{
        auth::v1 as pb,
        services::{
            AuthServiceClient, AuthServiceService, WalletServiceClient, WalletServiceService,
            register_auth_service, register_wallet_service,
        },
        wallet::v1 as wallet_pb,
    },
};
use rust_micro::{
    broker::memory::MemoryBroker, cmd::Config as MicroConfig, registry::memory::MemoryRegistry,
    service::Service as MicroService, transport::memory::MemoryTransport,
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
    assert_eq!(config.auth_addr, "dns:///localhost:9082");
    assert_eq!(config.transfer_url.as_str(), "http://localhost:8083/");
    assert_eq!(config.webhook_url.as_str(), "http://localhost:8085/");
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
        ("LOG_LEVEL".to_owned(), "verbose".to_owned()),
    ]);
    let mut env = Env::new(|key: &str| vars.get(key).cloned());
    let error = match gateway::config::load(&mut env) {
        Ok(_) => panic!("the configuration should be refused"),
        Err(error) => error,
    };
    let message = error.to_string();
    for key in ["GATEWAY_IP_LIMIT, GATEWAY_USER_LIMIT:", "LOG_LEVEL:"] {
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
        "/v1/transfers/abc",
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
        transfers: Some(format!("http://{addr}").parse().unwrap()),
        verifier: Some(verifier()),
        ..Default::default()
    });
    let auth_token = token(Uuid::new_v4());

    let mut request = Request::builder()
        .method("GET")
        .uri("/v1/transfers/abc")
        .header(header::AUTHORIZATION, format!("Bearer {auth_token}"))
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
        "/v1/transfers/abc",
        any(|headers: axum::http::HeaderMap| async move {
            let auth = headers
                .get(header::AUTHORIZATION)
                .and_then(|value| value.to_str().ok())
                .unwrap_or("");
            (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/json")],
                json!({"auth": auth, "transfers": []}).to_string(),
            )
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, upstream).await.unwrap();
    });
    let gateway = gateway::new(GatewayConfig {
        transfers: Some(format!("http://{addr}").parse().unwrap()),
        verifier: Some(verifier()),
        ..Default::default()
    });
    let user = Uuid::new_v4();
    let auth_token = token(user);

    let anonymous = gateway
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/transfers/abc")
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

    let transfers = gateway
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/transfers/abc")
                .header(header::AUTHORIZATION, format!("Bearer {auth_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(transfers.status(), StatusCode::OK);
    let body = read_body(transfers).await;
    assert_eq!(body["transfers"], json!([]));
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

struct FakeAuth;

fn auth_error(error: AppError) -> rust_micro::Error {
    error.to_micro_error("auth")
}

fn fake_tokens(seed: &str) -> pb::Tokens {
    pb::Tokens {
        access_token: format!("access-{seed}"),
        expires_in: 900,
        refresh_token: format!("refresh-{seed}"),
    }
}

fn fake_user(email: String) -> pb::User {
    pb::User {
        id: Uuid::new_v4().to_string(),
        email,
        created_at: Some(prost_types::Timestamp {
            seconds: 1_700_000_000,
            nanos: 0,
        }),
    }
}

#[rust_micro::async_trait]
impl AuthServiceService for FakeAuth {
    async fn register(
        &self,
        _ctx: rust_micro::Context,
        request: pb::RegisterRequest,
    ) -> rust_micro::Result<pb::RegisterResponse> {
        if request.email == "taken@example.com" {
            return Err(auth_error(
                AppError::conflict().detail("email already registered"),
            ));
        }
        Ok(pb::RegisterResponse {
            user: Some(fake_user(request.email)),
        })
    }

    async fn login(
        &self,
        _ctx: rust_micro::Context,
        request: pb::LoginRequest,
    ) -> rust_micro::Result<pb::LoginResponse> {
        if request.email == "bad@example.com" {
            return Err(auth_error(
                AppError::unauthenticated().detail("invalid credentials"),
            ));
        }
        Ok(pb::LoginResponse {
            tokens: Some(fake_tokens("login")),
        })
    }

    async fn refresh(
        &self,
        _ctx: rust_micro::Context,
        _request: pb::RefreshRequest,
    ) -> rust_micro::Result<pb::RefreshResponse> {
        Ok(pb::RefreshResponse {
            tokens: Some(fake_tokens("refresh")),
        })
    }

    async fn logout(
        &self,
        _ctx: rust_micro::Context,
        _request: pb::LogoutRequest,
    ) -> rust_micro::Result<pb::LogoutResponse> {
        Ok(pb::LogoutResponse {})
    }

    async fn me(
        &self,
        ctx: rust_micro::Context,
        _request: pb::MeRequest,
    ) -> rust_micro::Result<pb::MeResponse> {
        let header = ctx.value("authorization").unwrap_or("").to_owned();
        if header.is_empty() {
            return Err(auth_error(
                micro_payments_rs::platform::authn::missing_token(),
            ));
        }
        Ok(pb::MeResponse {
            user: Some(fake_user(header)),
        })
    }

    async fn get_user(
        &self,
        _ctx: rust_micro::Context,
        request: pb::GetUserRequest,
    ) -> rust_micro::Result<pb::GetUserResponse> {
        Ok(pb::GetUserResponse {
            user: Some(pb::User {
                id: request.id,
                email: "alice@example.com".to_owned(),
                created_at: Some(prost_types::Timestamp {
                    seconds: 1_700_000_000,
                    nanos: 0,
                }),
            }),
        })
    }
}

#[tokio::test]
async fn gateway_auth_routes_translate_rust_micro_grpc() {
    let rpc = MicroService::builder()
        .name("auth")
        .registry(Arc::new(MemoryRegistry::new()))
        .transport(Arc::new(MemoryTransport::new()))
        .broker(Arc::new(MemoryBroker::new()))
        .from_config(MicroConfig {
            server_address: "127.0.0.1:0".to_owned(),
            ..MicroConfig::default()
        })
        .build()
        .unwrap();
    register_auth_service(rpc.server(), Arc::new(FakeAuth)).unwrap();
    rpc.start().await.unwrap();
    let client = AuthServiceClient::new(rpc.client().clone(), "auth");
    let gateway = gateway::new(GatewayConfig {
        auth: Some(client),
        verifier: Some(verifier()),
        ..Default::default()
    });

    let registered = gateway
        .clone()
        .oneshot(
            Request::post("/v1/auth/register")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"email": "alice@example.com", "password": "correct horse battery staple"})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(registered.status(), StatusCode::CREATED);
    let body = read_body(registered).await;
    assert_eq!(body["email"], "alice@example.com");
    assert_eq!(body["created_at"], "2023-11-14T22:13:20Z");

    let taken = gateway
        .clone()
        .oneshot(
            Request::post("/v1/auth/register")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"email": "taken@example.com", "password": "correct horse battery staple"})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(taken.status(), StatusCode::CONFLICT);
    assert_eq!(read_body(taken).await["error"]["code"], "conflict");

    let login = gateway
        .clone()
        .oneshot(
            Request::post("/v1/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"email": "alice@example.com", "password": "correct horse battery staple"})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login.status(), StatusCode::OK);
    assert_eq!(
        login.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-store"
    );
    let body = read_body(login).await;
    assert_eq!(body["access_token"], "access-login");
    assert_eq!(body["refresh_token"], "refresh-login");
    assert_eq!(body["token_type"], "Bearer");
    assert_eq!(body["expires_in"], 900);

    let bad_login = gateway
        .clone()
        .oneshot(
            Request::post("/v1/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"email": "bad@example.com", "password": "wrong"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_login.status(), StatusCode::UNAUTHORIZED);
    let body = read_body(bad_login).await;
    assert_eq!(body["error"]["code"], "unauthenticated");

    let refreshed = gateway
        .clone()
        .oneshot(
            Request::post("/v1/auth/refresh")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"refresh_token": "refresh-login"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(refreshed.status(), StatusCode::OK);
    assert_eq!(
        refreshed.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-store"
    );
    assert_eq!(read_body(refreshed).await["access_token"], "access-refresh");

    let auth_token = token(Uuid::new_v4());
    let me = gateway
        .clone()
        .oneshot(
            Request::get("/v1/auth/me")
                .header(header::AUTHORIZATION, format!("Bearer {auth_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(me.status(), StatusCode::OK);
    assert_eq!(read_body(me).await["email"], format!("Bearer {auth_token}"));

    let logout = gateway
        .clone()
        .oneshot(
            Request::post("/v1/auth/logout")
                .header(header::AUTHORIZATION, format!("Bearer {auth_token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"refresh_token": "refresh-login"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(logout.status(), StatusCode::NO_CONTENT);

    rpc.stop().await.unwrap();
}

#[allow(dead_code)]
fn _assert_app_error(_: AppError) {}

struct FakeWallet;

fn wallet_money(amount: i64, currency: &str) -> wallet_pb::Money {
    wallet_pb::Money {
        amount_minor: amount,
        currency: currency.to_owned(),
    }
}

fn wallet_quote(transaction_id: &str) -> wallet_pb::Quote {
    wallet_pb::Quote {
        id: "quote-1".to_owned(),
        sell: Some(wallet_money(10_000, "USD")),
        buy: Some(wallet_money(9_215, "EUR")),
        fee: Some(wallet_money(50, "USD")),
        rate: "0.9215".to_owned(),
        expires_at: Some(prost_types::Timestamp {
            seconds: 1_700_000_000,
            nanos: 0,
        }),
        transaction_id: transaction_id.to_owned(),
    }
}

#[rust_micro::async_trait]
impl WalletServiceService for FakeWallet {
    async fn create_wallet(
        &self,
        _ctx: rust_micro::Context,
        _request: wallet_pb::CreateWalletRequest,
    ) -> rust_micro::Result<wallet_pb::CreateWalletResponse> {
        Ok(wallet_pb::CreateWalletResponse { wallet: None })
    }

    async fn get_wallet(
        &self,
        _ctx: rust_micro::Context,
        _request: wallet_pb::GetWalletRequest,
    ) -> rust_micro::Result<wallet_pb::GetWalletResponse> {
        Ok(wallet_pb::GetWalletResponse { wallet: None })
    }

    async fn get_balance(
        &self,
        _ctx: rust_micro::Context,
        _request: wallet_pb::GetBalanceRequest,
    ) -> rust_micro::Result<wallet_pb::GetBalanceResponse> {
        Ok(wallet_pb::GetBalanceResponse {
            wallet_id: String::new(),
            balance: None,
        })
    }

    async fn deposit(
        &self,
        _ctx: rust_micro::Context,
        _request: wallet_pb::DepositRequest,
    ) -> rust_micro::Result<wallet_pb::DepositResponse> {
        Ok(wallet_pb::DepositResponse {
            transaction_id: String::new(),
            wallet_id: String::new(),
            amount: None,
            create_time: None,
        })
    }

    async fn transfer(
        &self,
        _ctx: rust_micro::Context,
        _request: wallet_pb::TransferRequest,
    ) -> rust_micro::Result<wallet_pb::TransferResponse> {
        Ok(wallet_pb::TransferResponse {
            transaction_id: String::new(),
            from_wallet_id: String::new(),
            to_wallet_id: String::new(),
            amount: None,
            create_time: None,
        })
    }

    async fn list_entries(
        &self,
        _ctx: rust_micro::Context,
        _request: wallet_pb::ListEntriesRequest,
    ) -> rust_micro::Result<wallet_pb::ListEntriesResponse> {
        Ok(wallet_pb::ListEntriesResponse {
            entries: vec![wallet_pb::Entry {
                id: 7,
                transaction_id: "tx-1".to_owned(),
                direction: "credit".to_owned(),
                amount: Some(wallet_money(1500, "USD")),
                create_time: Some(prost_types::Timestamp {
                    seconds: 1_700_000_000,
                    nanos: 0,
                }),
            }],
            next_cursor: "next".to_owned(),
        })
    }

    async fn get_statement(
        &self,
        _ctx: rust_micro::Context,
        _request: wallet_pb::GetStatementRequest,
    ) -> rust_micro::Result<wallet_pb::GetStatementResponse> {
        Ok(wallet_pb::GetStatementResponse {
            lines: vec![wallet_pb::StatementLine {
                posted_at: Some(prost_types::Timestamp {
                    seconds: 1_700_000_000,
                    nanos: 0,
                }),
                transaction_id: "11111111-1111-4111-8111-111111111111".to_owned(),
                description: "=HYPERLINK(evil)".to_owned(),
                amount_minor: 1500,
                balance_minor: 1500,
                currency: "USD".to_owned(),
            }],
        })
    }

    async fn quote(
        &self,
        _ctx: rust_micro::Context,
        _request: wallet_pb::QuoteRequest,
    ) -> rust_micro::Result<wallet_pb::QuoteResponse> {
        Ok(wallet_pb::QuoteResponse {
            quote: Some(wallet_quote("")),
        })
    }

    async fn convert(
        &self,
        ctx: rust_micro::Context,
        request: wallet_pb::ConvertRequest,
    ) -> rust_micro::Result<wallet_pb::ConvertResponse> {
        if request.idempotency_key == "replay" {
            ctx.set_response_value("Idempotent-Replayed", "true");
        }
        Ok(wallet_pb::ConvertResponse {
            quote: Some(wallet_quote("tx-2")),
        })
    }
}

fn wallet_request(
    method: &str,
    uri: &str,
    token: &str,
    key: Option<&str>,
    body: Value,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    if let Some(key) = key {
        builder = builder.header("idempotency-key", key);
    }
    builder.body(Body::from(body.to_string())).unwrap()
}

#[tokio::test]
async fn gateway_wallet_entries_statements_and_fx_translate_proto() {
    let rpc = MicroService::builder()
        .name("wallet")
        .registry(Arc::new(MemoryRegistry::new()))
        .transport(Arc::new(MemoryTransport::new()))
        .broker(Arc::new(MemoryBroker::new()))
        .from_config(MicroConfig {
            server_address: "127.0.0.1:0".to_owned(),
            ..MicroConfig::default()
        })
        .build()
        .unwrap();
    register_wallet_service(rpc.server(), Arc::new(FakeWallet)).unwrap();
    rpc.start().await.unwrap();
    let client = WalletServiceClient::new(rpc.client().clone(), "wallet");
    let gateway = gateway::new(GatewayConfig {
        wallet: Some(client),
        verifier: Some(verifier()),
        ..Default::default()
    });
    let auth = token(Uuid::new_v4());

    let entries = gateway
        .clone()
        .oneshot(wallet_request(
            "GET",
            "/v1/wallets/abc/entries?limit=2",
            &auth,
            None,
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(entries.status(), StatusCode::OK);
    let body = read_body(entries).await;
    assert_eq!(body["entries"][0]["id"], 7);
    assert_eq!(body["entries"][0]["direction"], "credit");
    assert_eq!(body["entries"][0]["amount"]["amount"], 1500);
    assert_eq!(body["entries"][0]["created_at"], "2023-11-14T22:13:20Z");
    assert_eq!(body["next_cursor"], "next");

    let statement = gateway
        .clone()
        .oneshot(wallet_request(
            "GET",
            "/v1/wallets/abc/statement.csv?from=2026-12-19&to=2026-12-19",
            &auth,
            None,
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(statement.status(), StatusCode::OK);
    assert_eq!(
        statement
            .headers()
            .get(header::CONTENT_DISPOSITION)
            .unwrap(),
        "attachment; filename=\"statement-2026-12-19-to-2026-12-19.csv\""
    );
    let bytes = statement.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    assert_eq!(
        text,
        "date,description,amount,balance,currency,transaction_id\n\
         2023-11-14T22:13:20Z,'=HYPERLINK(evil),15.00,15.00,USD,11111111-1111-4111-8111-111111111111\n"
    );

    let quoted = gateway
        .clone()
        .oneshot(wallet_request(
            "POST",
            "/v1/fx/quotes",
            &auth,
            None,
            json!({"from": "USD", "to": "EUR", "sell_amount": 10000, "buy_amount": 0}),
        ))
        .await
        .unwrap();
    assert_eq!(quoted.status(), StatusCode::CREATED);
    let body = read_body(quoted).await;
    assert_eq!(body["id"], "quote-1");
    assert_eq!(body["rate"], "0.9215");
    assert_eq!(body["buy"]["amount"], 9215);
    assert!(body.get("transaction_id").is_none());

    let converted = gateway
        .clone()
        .oneshot(wallet_request(
            "POST",
            "/v1/fx/conversions",
            &auth,
            Some("replay"),
            json!({"quote_id": "11111111-1111-4111-8111-111111111111"}),
        ))
        .await
        .unwrap();
    assert_eq!(converted.status(), StatusCode::CREATED);
    assert_eq!(
        converted.headers().get("Idempotent-Replayed").unwrap(),
        "true"
    );
    let body = read_body(converted).await;
    assert_eq!(body["transaction_id"], "tx-2");

    rpc.stop().await.unwrap();
}

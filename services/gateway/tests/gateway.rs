//! Gateway coverage: config, error mapping, CORS, rate limits, and proxying.

mod common;
use common::Signer;

use std::{
    collections::BTreeMap,
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicI32, Ordering},
    },
    time::Duration,
};

use axum::{
    body::Body,
    extract::ConnectInfo,
    http::{Request, StatusCode, header},
    response::Response,
};
use base64::Engine as _;
use chrono::Utc;
use gateway::{self, GatewayConfig, Limiter, ratelimit};
use http_body_util::BodyExt;
use payments_shared::{
    platform::{
        authn::Verifier,
        config::Env,
        errors::{AppError, ErrorCode},
        rpc,
    },
    proto::generated::{
        auth::v1 as pb,
        services::{
            AuthServiceClient, AuthServiceService, TransferServiceClient, TransferServiceService,
            WalletServiceClient, WalletServiceService, WebhookServiceClient, WebhookServiceService,
            register_auth_service, register_transfer_service, register_wallet_service,
            register_webhook_service,
        },
        transfer::v1 as transfer_pb,
        wallet::v1 as wallet_pb,
        webhook::v1 as webhook_pb,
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
    assert_eq!(config.transfer_addr, "dns:///localhost:9083");
    assert_eq!(config.webhook_addr, "dns:///localhost:9085");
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
    let response = |code: ErrorCode, message: &str| wallet_pb::CreateWalletResponse {
        wallet: None,
        result: Some(payments_shared::platform::rpc::RpcResult {
            err_code: code.code(),
            message: message.to_owned(),
            fields: Default::default(),
        }),
    };
    let mapped = rpc::check(Ok::<_, rust_micro::Error>(response(
        ErrorCode::InsufficientFunds,
        "wallet 1: insufficient funds",
    )))
    .unwrap_err();
    assert_eq!(mapped.status(), 422);
    assert_eq!(mapped.code(), ErrorCode::InsufficientFunds.code());

    let mut fields = BTreeMap::new();
    fields.insert("currency".to_owned(), "must be a currency code".to_owned());
    let invalid = rpc::check(Ok::<_, rust_micro::Error>(
        wallet_pb::CreateWalletResponse {
            wallet: None,
            result: Some(payments_shared::platform::rpc::RpcResult {
                err_code: ErrorCode::InvalidInput.code(),
                message: "invalid input: currency".to_owned(),
                fields: fields.into_iter().collect(),
            }),
        },
    ))
    .unwrap_err();
    assert_eq!(invalid.status(), 422);
    assert_eq!(
        invalid.fields().unwrap()["currency"],
        "must be a currency code"
    );

    let mapped = rpc::check::<wallet_pb::CreateWalletResponse>(Err(rust_micro::Error::with_code(
        "wallet", 503, "down",
    )))
    .unwrap_err();
    assert_eq!(mapped.status(), 502);
    assert_eq!(mapped.code(), ErrorCode::UpstreamUnavailable.code());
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
async fn private_routes_require_auth_and_limit_bodies() {
    let gateway = gateway::new(GatewayConfig {
        verifier: Some(verifier()),
        ..Default::default()
    });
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

    let oversized = gateway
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
        ErrorCode::BodyTooLarge.code()
    );
}

struct FakeAuth;

fn auth_error<T: rpc::HasResult + Default>(error: AppError) -> rust_micro::Result<T> {
    rpc::finish(Err(error), "auth")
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
            return auth_error(AppError::conflict().detail("email already registered"));
        }
        Ok(pb::RegisterResponse {
            user: Some(fake_user(request.email)),
            result: None,
        })
    }

    async fn login(
        &self,
        _ctx: rust_micro::Context,
        request: pb::LoginRequest,
    ) -> rust_micro::Result<pb::LoginResponse> {
        if request.email == "bad@example.com" {
            return auth_error(AppError::unauthenticated().detail("invalid credentials"));
        }
        Ok(pb::LoginResponse {
            tokens: Some(fake_tokens("login")),
            result: None,
        })
    }

    async fn refresh(
        &self,
        _ctx: rust_micro::Context,
        _request: pb::RefreshRequest,
    ) -> rust_micro::Result<pb::RefreshResponse> {
        Ok(pb::RefreshResponse {
            tokens: Some(fake_tokens("refresh")),
            result: None,
        })
    }

    async fn logout(
        &self,
        _ctx: rust_micro::Context,
        _request: pb::LogoutRequest,
    ) -> rust_micro::Result<pb::LogoutResponse> {
        Ok(pb::LogoutResponse { result: None })
    }

    async fn me(
        &self,
        ctx: rust_micro::Context,
        _request: pb::MeRequest,
    ) -> rust_micro::Result<pb::MeResponse> {
        let header = ctx.value("authorization").unwrap_or("").to_owned();
        if header.is_empty() {
            return auth_error(payments_shared::platform::authn::missing_token());
        }
        Ok(pb::MeResponse {
            user: Some(fake_user(header)),
            result: None,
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
            result: None,
        })
    }

    async fn list_users(
        &self,
        _ctx: rust_micro::Context,
        _request: pb::ListUsersRequest,
    ) -> rust_micro::Result<pb::ListUsersResponse> {
        Ok(pb::ListUsersResponse::default())
    }

    async fn set_user_roles(
        &self,
        _ctx: rust_micro::Context,
        _request: pb::SetUserRolesRequest,
    ) -> rust_micro::Result<pb::SetUserRolesResponse> {
        Ok(pb::SetUserRolesResponse::default())
    }

    async fn list_audit_log(
        &self,
        _ctx: rust_micro::Context,
        _request: pb::ListAuditLogRequest,
    ) -> rust_micro::Result<pb::ListAuditLogResponse> {
        Ok(pb::ListAuditLogResponse::default())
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
    assert_eq!(
        read_body(taken).await["error"]["code"],
        ErrorCode::Conflict.code()
    );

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
    assert_eq!(body["error"]["code"], ErrorCode::Unauthenticated.code());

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
        Ok(wallet_pb::CreateWalletResponse {
            wallet: None,
            result: None,
        })
    }

    async fn get_wallet(
        &self,
        _ctx: rust_micro::Context,
        _request: wallet_pb::GetWalletRequest,
    ) -> rust_micro::Result<wallet_pb::GetWalletResponse> {
        Ok(wallet_pb::GetWalletResponse {
            wallet: None,
            result: None,
        })
    }

    async fn get_balance(
        &self,
        _ctx: rust_micro::Context,
        _request: wallet_pb::GetBalanceRequest,
    ) -> rust_micro::Result<wallet_pb::GetBalanceResponse> {
        Ok(wallet_pb::GetBalanceResponse {
            wallet_id: String::new(),
            balance: None,
            result: None,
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
            result: None,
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
            result: None,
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
            result: None,
        })
    }

    async fn get_statement(
        &self,
        _ctx: rust_micro::Context,
        _request: wallet_pb::GetStatementRequest,
    ) -> rust_micro::Result<wallet_pb::GetStatementResponse> {
        Ok(wallet_pb::GetStatementResponse {
            lines: vec![
                wallet_pb::StatementLine {
                    posted_at: Some(prost_types::Timestamp {
                        seconds: 1_700_000_000,
                        nanos: 0,
                    }),
                    transaction_id: "11111111-1111-4111-8111-111111111111".to_owned(),
                    description: "=HYPERLINK(evil)".to_owned(),
                    amount_minor: 1500,
                    balance_minor: 1500,
                    currency: "USD".to_owned(),
                },
                wallet_pb::StatementLine {
                    posted_at: Some(prost_types::Timestamp {
                        seconds: 1_700_000_000,
                        nanos: 0,
                    }),
                    transaction_id: "22222222-2222-4222-8222-222222222222".to_owned(),
                    description: "jpy deposit".to_owned(),
                    amount_minor: 1500,
                    balance_minor: 2500,
                    currency: "JPY".to_owned(),
                },
                wallet_pb::StatementLine {
                    posted_at: Some(prost_types::Timestamp {
                        seconds: 1_700_000_000,
                        nanos: 0,
                    }),
                    transaction_id: "33333333-3333-4333-8333-333333333333".to_owned(),
                    description: "kwd deposit".to_owned(),
                    amount_minor: 1500,
                    balance_minor: 2500,
                    currency: "KWD".to_owned(),
                },
            ],
            result: None,
        })
    }

    async fn quote(
        &self,
        _ctx: rust_micro::Context,
        _request: wallet_pb::QuoteRequest,
    ) -> rust_micro::Result<wallet_pb::QuoteResponse> {
        Ok(wallet_pb::QuoteResponse {
            quote: Some(wallet_quote("")),
            result: None,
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
            result: None,
        })
    }

    async fn list_conversions(
        &self,
        _ctx: rust_micro::Context,
        _request: wallet_pb::ListConversionsRequest,
    ) -> rust_micro::Result<wallet_pb::ListConversionsResponse> {
        Ok(wallet_pb::ListConversionsResponse {
            conversions: vec![wallet_pb::Conversion {
                transaction_id: "tx-conversion-1".to_owned(),
                quote_id: "quote-1".to_owned(),
                sell: Some(wallet_money(10_000, "USD")),
                buy: Some(wallet_money(9_215, "EUR")),
                fee: Some(wallet_money(50, "USD")),
                rate: "0.9215".to_owned(),
                status: "completed".to_owned(),
                create_time: Some(prost_types::Timestamp {
                    seconds: 1_700_000_000,
                    nanos: 0,
                }),
            }],
            next_cursor: "next-conversion".to_owned(),
            result: None,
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
         2023-11-14T22:13:20Z,'=HYPERLINK(evil),15.00,15.00,USD,11111111-1111-4111-8111-111111111111\n\
         2023-11-14T22:13:20Z,jpy deposit,1500,2500,JPY,22222222-2222-4222-8222-222222222222\n\
         2023-11-14T22:13:20Z,kwd deposit,1.500,2.500,KWD,33333333-3333-4333-8333-333333333333\n"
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

    let conversions = gateway
        .clone()
        .oneshot(wallet_request(
            "GET",
            "/v1/fx/conversions?cursor=abc&limit=2",
            &auth,
            None,
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(conversions.status(), StatusCode::OK);
    let body = read_body(conversions).await;
    assert_eq!(body["conversions"][0]["id"], "tx-conversion-1");
    assert_eq!(body["conversions"][0]["quote_id"], "quote-1");
    assert_eq!(body["conversions"][0]["sell"]["amount"], 10000);
    assert_eq!(body["conversions"][0]["sell"]["currency"], "USD");
    assert_eq!(body["conversions"][0]["buy"]["amount"], 9215);
    assert_eq!(body["conversions"][0]["buy"]["currency"], "EUR");
    assert_eq!(body["conversions"][0]["fee"]["amount"], 50);
    assert_eq!(body["conversions"][0]["rate"], "0.9215");
    assert_eq!(body["conversions"][0]["status"], "completed");
    assert_eq!(body["conversions"][0]["created_at"], "2023-11-14T22:13:20Z");
    assert_eq!(body["next_cursor"], "next-conversion");

    let anonymous = gateway
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/fx/conversions")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);

    rpc.stop().await.unwrap();
}

struct TransferSeen {
    authorization: String,
    request_id: String,
    deadline_bounded: bool,
}

struct FakeTransfer {
    seen: Arc<Mutex<TransferSeen>>,
}

fn fake_transfer() -> (Arc<FakeTransfer>, Arc<Mutex<TransferSeen>>) {
    let seen = Arc::new(Mutex::new(TransferSeen {
        authorization: String::new(),
        request_id: String::new(),
        deadline_bounded: false,
    }));
    (
        Arc::new(FakeTransfer {
            seen: Arc::clone(&seen),
        }),
        seen,
    )
}

fn transfer_error<T: rpc::HasResult + Default>(error: AppError) -> rust_micro::Result<T> {
    rpc::finish(Err(error), "transfer")
}

fn transfer_message(
    id: &str,
    from: &str,
    to: &str,
    amount: i64,
    currency: &str,
    state: &str,
    failure_reason: &str,
) -> transfer_pb::Transfer {
    transfer_pb::Transfer {
        id: id.to_owned(),
        from_wallet_id: from.to_owned(),
        to_wallet_id: to.to_owned(),
        amount,
        currency: currency.to_owned(),
        state: state.to_owned(),
        failure_reason: failure_reason.to_owned(),
        created_at: Some(prost_types::Timestamp {
            seconds: 1_700_000_000,
            nanos: 0,
        }),
        updated_at: Some(prost_types::Timestamp {
            seconds: 1_700_000_100,
            nanos: 0,
        }),
    }
}

#[rust_micro::async_trait]
impl TransferServiceService for FakeTransfer {
    async fn create_transfer(
        &self,
        ctx: rust_micro::Context,
        request: transfer_pb::CreateTransferRequest,
    ) -> rust_micro::Result<transfer_pb::CreateTransferResponse> {
        {
            let mut seen = self.seen.lock().unwrap();
            seen.authorization = ctx.value("authorization").unwrap_or("").to_owned();
            seen.request_id = ctx.value("x-request-id").unwrap_or("").to_owned();
            seen.deadline_bounded = ctx
                .remaining()
                .is_some_and(|remaining| remaining <= Duration::from_secs(5));
        }
        if request.currency == "bad" {
            let mut fields = BTreeMap::new();
            fields.insert("currency".to_owned(), "must be a currency code".to_owned());
            return transfer_error(AppError::validation(fields));
        }
        if request.idempotency_key == "replay" {
            ctx.set_response_value("Idempotent-Replayed", "true");
        }
        let id = ctx
            .value("x-request-id")
            .filter(|value| !value.is_empty())
            .unwrap_or("transfer-1")
            .to_owned();
        Ok(transfer_pb::CreateTransferResponse {
            transfer: Some(transfer_message(
                &id,
                &request.from_wallet_id,
                &request.to_wallet_id,
                request.amount,
                &request.currency,
                "pending",
                "",
            )),
            result: None,
        })
    }

    async fn get_transfer(
        &self,
        _ctx: rust_micro::Context,
        request: transfer_pb::GetTransferRequest,
    ) -> rust_micro::Result<transfer_pb::GetTransferResponse> {
        if request.transfer_id == "missing" {
            return transfer_error(AppError::not_found_message("transfer not found"));
        }
        Ok(transfer_pb::GetTransferResponse {
            transfer: Some(transfer_message(
                &request.transfer_id,
                "from-wallet",
                "to-wallet",
                1500,
                "USD",
                "in_review",
                "review_rejected",
            )),
            result: None,
        })
    }

    async fn approve_transfer(
        &self,
        _ctx: rust_micro::Context,
        request: transfer_pb::ApproveTransferRequest,
    ) -> rust_micro::Result<transfer_pb::ApproveTransferResponse> {
        Ok(transfer_pb::ApproveTransferResponse {
            transfer: Some(transfer_message(
                &request.transfer_id,
                "from-wallet",
                "to-wallet",
                1500,
                "USD",
                "funds_held",
                "",
            )),
            result: None,
        })
    }

    async fn reject_transfer(
        &self,
        _ctx: rust_micro::Context,
        request: transfer_pb::RejectTransferRequest,
    ) -> rust_micro::Result<transfer_pb::RejectTransferResponse> {
        Ok(transfer_pb::RejectTransferResponse {
            transfer: Some(transfer_message(
                &request.transfer_id,
                "from-wallet",
                "to-wallet",
                1500,
                "USD",
                "compensating",
                "review_rejected",
            )),
            result: None,
        })
    }

    async fn list_review_transfers(
        &self,
        _ctx: rust_micro::Context,
        _request: transfer_pb::ListReviewTransfersRequest,
    ) -> rust_micro::Result<transfer_pb::ListReviewTransfersResponse> {
        Ok(transfer_pb::ListReviewTransfersResponse::default())
    }

    async fn list_transfers(
        &self,
        _ctx: rust_micro::Context,
        _request: transfer_pb::ListTransfersRequest,
    ) -> rust_micro::Result<transfer_pb::ListTransfersResponse> {
        Ok(transfer_pb::ListTransfersResponse::default())
    }

    async fn get_review_transfer_detail(
        &self,
        _ctx: rust_micro::Context,
        _request: transfer_pb::GetReviewTransferDetailRequest,
    ) -> rust_micro::Result<transfer_pb::GetReviewTransferDetailResponse> {
        Ok(transfer_pb::GetReviewTransferDetailResponse::default())
    }

    async fn list_audit_log(
        &self,
        _ctx: rust_micro::Context,
        _request: transfer_pb::ListAuditLogRequest,
    ) -> rust_micro::Result<transfer_pb::ListAuditLogResponse> {
        Ok(transfer_pb::ListAuditLogResponse::default())
    }
}

fn micro_service(name: &'static str) -> MicroService {
    MicroService::builder()
        .name(name)
        .registry(Arc::new(MemoryRegistry::new()))
        .transport(Arc::new(MemoryTransport::new()))
        .broker(Arc::new(MemoryBroker::new()))
        .from_config(MicroConfig {
            server_address: "127.0.0.1:0".to_owned(),
            ..MicroConfig::default()
        })
        .build()
        .unwrap()
}

#[tokio::test]
async fn gateway_transfer_routes_translate_rust_micro_grpc() {
    let (fake, seen) = fake_transfer();
    let rpc = micro_service("transfer");
    register_transfer_service(rpc.server(), fake).unwrap();
    rpc.start().await.unwrap();
    let client = TransferServiceClient::new(rpc.client().clone(), "transfer");
    let gateway = gateway::new(GatewayConfig {
        transfer: Some(client),
        verifier: Some(verifier()),
        ..Default::default()
    });
    let user = Uuid::new_v4();
    let auth_token = token(user);
    let from = "11111111-1111-4111-8111-111111111111";
    let to = "22222222-2222-4222-8222-222222222222";
    let request_body = json!({
        "from": from,
        "to": to,
        "amount": 1500,
        "currency": "USD",
    });

    let created = gateway
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/transfers")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {auth_token}"))
                .header("idempotency-key", "transfer-1")
                .header("x-request-id", "req-42")
                .body(Body::from(request_body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::ACCEPTED);
    assert_eq!(
        created.headers().get(header::LOCATION).unwrap(),
        "/v1/transfers/req-42"
    );
    assert!(created.headers().get("Idempotent-Replayed").is_none());
    let body = read_body(created).await;
    assert_eq!(body["id"], "req-42");
    assert_eq!(body["from"], from);
    assert_eq!(body["to"], to);
    assert_eq!(body["amount"], 1500);
    assert_eq!(body["currency"], "USD");
    assert_eq!(body["state"], "pending");
    assert!(body.get("failure_reason").is_none());
    assert_eq!(body["created_at"], "2023-11-14T22:13:20Z");
    assert_eq!(body["updated_at"], "2023-11-14T22:15:00Z");
    {
        let seen = seen.lock().unwrap();
        assert_eq!(seen.authorization, format!("Bearer {auth_token}"));
        assert_eq!(seen.request_id, "req-42");
        assert!(seen.deadline_bounded);
    }

    let replay = gateway
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/transfers")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {auth_token}"))
                .header("idempotency-key", "replay")
                .body(Body::from(request_body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(replay.status(), StatusCode::ACCEPTED);
    assert_eq!(replay.headers().get("Idempotent-Replayed").unwrap(), "true");

    let missing_key = gateway
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/transfers")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {auth_token}"))
                .body(Body::from(request_body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing_key.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        read_body(missing_key).await["error"]["code"],
        ErrorCode::IdempotencyKeyRequired.code()
    );

    let invalid = gateway
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/transfers")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {auth_token}"))
                .header("idempotency-key", "transfer-2")
                .body(Body::from(
                    json!({
                        "from": from,
                        "to": to,
                        "amount": 1500,
                        "currency": "bad",
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = read_body(invalid).await;
    assert_eq!(
        body["error"]["fields"]["currency"],
        "must be a currency code"
    );

    let got = gateway
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/transfers/req-42")
                .header(header::AUTHORIZATION, format!("Bearer {auth_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(got.status(), StatusCode::OK);
    let body = read_body(got).await;
    assert_eq!(body["id"], "req-42");
    assert_eq!(body["state"], "in_review");
    assert_eq!(body["failure_reason"], "review_rejected");

    let missing = gateway
        .oneshot(
            Request::builder()
                .uri("/v1/transfers/missing")
                .header(header::AUTHORIZATION, format!("Bearer {auth_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        read_body(missing).await["error"]["code"],
        ErrorCode::NotFound.code()
    );

    rpc.stop().await.unwrap();
}

fn webhook_error<T: rpc::HasResult + Default>(error: AppError) -> rust_micro::Result<T> {
    rpc::finish(Err(error), "webhook")
}

fn webhook_timestamp() -> prost_types::Timestamp {
    prost_types::Timestamp {
        seconds: 1_700_000_000,
        nanos: 0,
    }
}

struct FakeWebhook;

#[rust_micro::async_trait]
impl WebhookServiceService for FakeWebhook {
    async fn create_endpoint(
        &self,
        _ctx: rust_micro::Context,
        request: webhook_pb::CreateEndpointRequest,
    ) -> rust_micro::Result<webhook_pb::CreateEndpointResponse> {
        if request.url == "bad" {
            let mut fields = BTreeMap::new();
            fields.insert("url".to_owned(), "must be an absolute URL".to_owned());
            fields.insert(
                "event_types".to_owned(),
                "must list one or more event types".to_owned(),
            );
            return webhook_error(AppError::validation(fields));
        }
        Ok(webhook_pb::CreateEndpointResponse {
            endpoint: Some(webhook_pb::WebhookEndpoint {
                id: "ep-1".to_owned(),
                user_id: "user-1".to_owned(),
                url: request.url,
                event_types: request.event_types,
                secret: "whsec_test".to_owned(),
                created_at: Some(webhook_timestamp()),
            }),
            result: None,
        })
    }

    async fn list_endpoints(
        &self,
        _ctx: rust_micro::Context,
        _request: webhook_pb::ListEndpointsRequest,
    ) -> rust_micro::Result<webhook_pb::ListEndpointsResponse> {
        Ok(webhook_pb::ListEndpointsResponse {
            endpoints: vec![webhook_pb::EndpointSummary {
                id: "ep-1".to_owned(),
                url: "https://example.com/hook".to_owned(),
                event_types: vec!["transfer.completed.v1".to_owned()],
                created_at: Some(webhook_timestamp()),
            }],
            result: None,
        })
    }

    async fn delete_endpoint(
        &self,
        _ctx: rust_micro::Context,
        request: webhook_pb::DeleteEndpointRequest,
    ) -> rust_micro::Result<webhook_pb::DeleteEndpointResponse> {
        if request.endpoint_id == "missing" {
            return webhook_error(AppError::not_found_message("webhook endpoint not found"));
        }
        Ok(webhook_pb::DeleteEndpointResponse { result: None })
    }

    async fn list_deliveries(
        &self,
        _ctx: rust_micro::Context,
        _request: webhook_pb::ListDeliveriesRequest,
    ) -> rust_micro::Result<webhook_pb::ListDeliveriesResponse> {
        Ok(webhook_pb::ListDeliveriesResponse {
            deliveries: vec![webhook_pb::DeliverySummary {
                id: "delivery-1".to_owned(),
                event_id: "event-1".to_owned(),
                event_type: "transfer.completed.v1".to_owned(),
                state: "failed".to_owned(),
                attempts: 2,
                last_status: 500,
                last_error: "receiver answered 500".to_owned(),
                last_response_ms: 42,
                next_attempt_at: Some(webhook_timestamp()),
                created_at: Some(webhook_timestamp()),
            }],
            result: None,
        })
    }

    async fn replay_delivery(
        &self,
        _ctx: rust_micro::Context,
        request: webhook_pb::ReplayDeliveryRequest,
    ) -> rust_micro::Result<webhook_pb::ReplayDeliveryResponse> {
        if request.delivery_id == "missing" {
            return webhook_error(AppError::not_found_message("webhook delivery not found"));
        }
        Ok(webhook_pb::ReplayDeliveryResponse {
            id: request.delivery_id,
            state: "pending".to_owned(),
            result: None,
        })
    }
}

#[tokio::test]
async fn gateway_webhook_routes_translate_rust_micro_grpc() {
    let rpc = micro_service("webhook");
    register_webhook_service(rpc.server(), Arc::new(FakeWebhook)).unwrap();
    rpc.start().await.unwrap();
    let client = WebhookServiceClient::new(rpc.client().clone(), "webhook");
    let gateway = gateway::new(GatewayConfig {
        webhook: Some(client),
        verifier: Some(verifier()),
        ..Default::default()
    });
    let auth_token = token(Uuid::new_v4());

    let created = gateway
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/webhooks/endpoints")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {auth_token}"))
                .body(Body::from(
                    json!({
                        "url": "https://example.com/hook",
                        "event_types": ["transfer.completed.v1"],
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let body = read_body(created).await;
    assert_eq!(body["id"], "ep-1");
    assert_eq!(body["user_id"], "user-1");
    assert_eq!(body["url"], "https://example.com/hook");
    assert_eq!(body["event_types"][0], "transfer.completed.v1");
    assert_eq!(body["secret"], "whsec_test");
    assert_eq!(body["created_at"], "2023-11-14T22:13:20Z");

    let bad = gateway
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/webhooks/endpoints")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {auth_token}"))
                .body(Body::from(
                    json!({"url": "bad", "event_types": []}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = read_body(bad).await;
    assert_eq!(body["error"]["fields"]["url"], "must be an absolute URL");
    assert_eq!(
        body["error"]["fields"]["event_types"],
        "must list one or more event types"
    );

    let listed = gateway
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/webhooks/endpoints")
                .header(header::AUTHORIZATION, format!("Bearer {auth_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(listed.status(), StatusCode::OK);
    let body = read_body(listed).await;
    assert_eq!(body["endpoints"][0]["id"], "ep-1");
    assert_eq!(body["endpoints"][0]["url"], "https://example.com/hook");
    assert!(body["endpoints"][0].get("secret").is_none());

    let deliveries = gateway
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/webhooks/deliveries?endpoint=11111111-1111-4111-8111-111111111111")
                .header(header::AUTHORIZATION, format!("Bearer {auth_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(deliveries.status(), StatusCode::OK);
    let body = read_body(deliveries).await;
    assert_eq!(body["deliveries"][0]["id"], "delivery-1");
    assert_eq!(body["deliveries"][0]["event_id"], "event-1");
    assert_eq!(body["deliveries"][0]["state"], "failed");
    assert_eq!(body["deliveries"][0]["attempts"], 2);
    assert_eq!(body["deliveries"][0]["last_status"], 500);
    assert_eq!(body["deliveries"][0]["last_response_ms"], 42);
    assert_eq!(body["deliveries"][0]["created_at"], "2023-11-14T22:13:20Z");

    let bad_query = gateway
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/webhooks/deliveries?endpoint=nope")
                .header(header::AUTHORIZATION, format!("Bearer {auth_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_query.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        read_body(bad_query).await["error"]["fields"]["endpoint"],
        "must be the ID of one of your endpoints"
    );

    let replayed = gateway
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/webhooks/deliveries/delivery-1/replay")
                .header(header::AUTHORIZATION, format!("Bearer {auth_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(replayed.status(), StatusCode::ACCEPTED);
    let body = read_body(replayed).await;
    assert_eq!(body["id"], "delivery-1");
    assert_eq!(body["state"], "pending");

    let deleted = gateway
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri("/v1/webhooks/endpoints/ep-1")
                .header(header::AUTHORIZATION, format!("Bearer {auth_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);
    let bytes = deleted.into_body().collect().await.unwrap().to_bytes();
    assert!(bytes.is_empty());

    let missing_delete = gateway
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri("/v1/webhooks/endpoints/missing")
                .header(header::AUTHORIZATION, format!("Bearer {auth_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing_delete.status(), StatusCode::NOT_FOUND);
    let body = read_body(missing_delete).await;
    assert_eq!(body["error"]["message"], "webhook endpoint not found");

    let missing_replay = gateway
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/webhooks/deliveries/missing/replay")
                .header(header::AUTHORIZATION, format!("Bearer {auth_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing_replay.status(), StatusCode::NOT_FOUND);
    let body = read_body(missing_replay).await;
    assert_eq!(body["error"]["message"], "webhook delivery not found");

    rpc.stop().await.unwrap();
}

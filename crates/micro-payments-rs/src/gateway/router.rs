//! The payments API's front door: routes requests to our services, and holds
//! no business rules.

use std::{sync::Arc, time::Duration};

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{HeaderValue, header},
    middleware::{Next, from_fn, from_fn_with_state},
    response::Response,
    routing::{any, get, post},
};
use redis::aio::ConnectionManager;
use reqwest::Url;
use rust_micro::registry::Registry;
use tower::ServiceBuilder;

use crate::{
    gateway::{
        auth::{self, AuthAPI},
        cors::{self, CorsState},
        errors::upstream_timeout,
        proxy::{self, Proxy},
        ratelimit::{self, Limiter, RateLimitState, client_ip_key, user_id_key},
        wallet::{self, WalletAPI},
    },
    platform::{
        authn::{self, User, Verifier},
        errors::AppError,
        http::{self as platform_http, error_response},
    },
    proto::generated::services::AuthServiceClient,
    wallet::grpc::WalletServiceClient,
};

/// How long each service gets to answer. Auth hashes passwords, slowly.
pub const AUTH_TIMEOUT: Duration = Duration::from_secs(5);
pub const WALLET_TIMEOUT: Duration = Duration::from_secs(3);
pub const TRANSFER_TIMEOUT: Duration = Duration::from_secs(3);
pub const WEBHOOK_TIMEOUT: Duration = Duration::from_secs(3);
/// The longest a report may take: a year of entries.
pub const REPORT_TIMEOUT: Duration = Duration::from_secs(60);

/// What the gateway needs: services, token checks, and limits.
#[derive(Clone)]
pub struct GatewayConfig {
    /// The auth service, over rust-micro gRPC.
    pub auth: Option<AuthServiceClient>,
    /// The transfer service, over HTTP.
    pub transfers: Option<Url>,
    /// The webhook service, over HTTP.
    pub webhooks: Option<Url>,
    /// The wallet's REST API, for entries and conversions.
    pub wallet_api: Option<Url>,
    /// The wallet service, over rust-micro gRPC.
    pub wallet: Option<WalletServiceClient>,
    /// Service discovery for the HTTP services behind the gateway.
    pub registry: Option<Arc<dyn Registry>>,
    pub verifier: Option<Verifier>,
    /// The rate limiters' buckets.
    pub redis: Option<ConnectionManager>,
    /// Requests per minute from one IP address, to public routes.
    pub ip_limit: i64,
    /// Requests per minute from one user.
    pub user_limit: i64,
    /// Browser apps that may call us.
    pub origins: Vec<String>,
    /// Read the client IP from `X-Forwarded-For`.
    pub trust_proxy: bool,
}

impl Default for GatewayConfig {
    fn default() -> Self {
        Self {
            auth: None,
            transfers: None,
            webhooks: None,
            wallet_api: None,
            wallet: None,
            registry: None,
            verifier: None,
            redis: None,
            ip_limit: 10,
            user_limit: 10,
            origins: Vec::new(),
            trust_proxy: false,
        }
    }
}

#[derive(Clone)]
struct AuthState {
    verifier: Option<Arc<Verifier>>,
}

#[derive(Clone)]
struct TimeoutState(Duration);

pub fn new(config: GatewayConfig) -> Router {
    let ip_limiter = Arc::new(match &config.redis {
        Some(redis) => Limiter::new(redis.clone(), config.ip_limit, Duration::from_secs(60)),
        None => Limiter::disabled(config.ip_limit, Duration::from_secs(60)),
    });
    let user_limiter = Arc::new(match &config.redis {
        Some(redis) => Limiter::new(redis.clone(), config.user_limit, Duration::from_secs(60)),
        None => Limiter::disabled(config.user_limit, Duration::from_secs(60)),
    });
    let verifier = config.verifier.map(Arc::new);

    let auth_api = Arc::new(AuthAPI::new(config.auth));
    let wallet_proxy = Arc::new(proxy_for(
        &config.registry,
        "wallet-web",
        config.wallet_api.clone(),
        Duration::from_secs(10),
    ));
    let statement_proxy = Arc::new(proxy_for(
        &config.registry,
        "wallet-web",
        config.wallet_api,
        REPORT_TIMEOUT,
    ));
    let transfer_proxy = Arc::new(proxy_for(
        &config.registry,
        "transfer",
        config.transfers,
        Duration::from_secs(10),
    ));
    let webhook_proxy = Arc::new(proxy_for(
        &config.registry,
        "webhook",
        config.webhooks,
        Duration::from_secs(10),
    ));
    let wallet_api = Arc::new(WalletAPI::new(config.wallet));

    let public_auth = public(
        Router::new()
            .route("/v1/auth/register", post(auth::register))
            .route("/v1/auth/login", post(auth::login))
            .route("/v1/auth/refresh", post(auth::refresh))
            .with_state(auth_api.clone()),
        ip_limiter.clone(),
        config.trust_proxy,
        AUTH_TIMEOUT,
    );
    let private_auth = private(
        Router::new()
            .route("/v1/auth/me", get(auth::me))
            .route("/v1/auth/logout", post(auth::logout))
            .with_state(auth_api),
        verifier.clone(),
        user_limiter.clone(),
        AUTH_TIMEOUT,
    );
    let wallet_rpc = private(
        Router::new()
            .route("/v1/wallets", post(wallet::create))
            .route("/v1/wallets/{id}", get(wallet::get))
            .route("/v1/wallets/{id}/balance", get(wallet::balance))
            .route("/v1/wallets/{id}/deposits", post(wallet::deposit))
            .with_state(wallet_api),
        verifier.clone(),
        user_limiter.clone(),
        WALLET_TIMEOUT,
    );
    let entries = private(
        Router::new()
            .route("/v1/wallets/{id}/entries", get(proxy::handler))
            .with_state(wallet_proxy.clone()),
        verifier.clone(),
        user_limiter.clone(),
        WALLET_TIMEOUT,
    );
    let statement = private(
        Router::new()
            .route("/v1/wallets/{id}/statement.csv", get(proxy::handler))
            .with_state(statement_proxy),
        verifier.clone(),
        user_limiter.clone(),
        REPORT_TIMEOUT,
    );
    let fx = private(
        Router::new()
            .route("/v1/fx/{*rest}", any(proxy::handler))
            .with_state(wallet_proxy),
        verifier.clone(),
        user_limiter.clone(),
        WALLET_TIMEOUT,
    );
    let transfers = private(
        Router::new()
            .route("/v1/transfers", post(proxy::handler))
            .route("/v1/transfers/{id}", get(proxy::handler))
            .with_state(transfer_proxy),
        verifier.clone(),
        user_limiter.clone(),
        TRANSFER_TIMEOUT,
    );
    let webhooks = private(
        Router::new()
            .route("/v1/webhooks/{*rest}", any(proxy::handler))
            .with_state(webhook_proxy),
        verifier,
        user_limiter,
        WEBHOOK_TIMEOUT,
    );

    let router = Router::new()
        .merge(public_auth)
        .merge(private_auth)
        .merge(wallet_rpc)
        .merge(entries)
        .merge(statement)
        .merge(fx)
        .merge(transfers)
        .merge(webhooks)
        .fallback(not_found);

    let cors_state = CorsState {
        origins: Arc::new(config.origins),
    };
    router.layer(
        ServiceBuilder::new()
            .layer(from_fn(platform_http::edge_request_context))
            .layer(from_fn(platform_http::access_log))
            .layer(from_fn(platform_http::recover))
            .layer(from_fn(secure_headers))
            .layer(from_fn_with_state(cors_state, cors::middleware))
            .layer(from_fn(limit_body)),
    )
}

fn proxy_for(
    registry: &Option<Arc<dyn Registry>>,
    service: &str,
    fallback: Option<Url>,
    header_timeout: Duration,
) -> Proxy {
    match registry {
        Some(registry) => Proxy::with_registry(registry.clone(), service, fallback, header_timeout),
        None => Proxy::with_header_timeout(fallback, header_timeout),
    }
}

fn public(router: Router, limiter: Arc<Limiter>, trust_proxy: bool, timeout: Duration) -> Router {
    router.layer(
        ServiceBuilder::new()
            .layer(from_fn_with_state(
                RateLimitState {
                    limiter,
                    key: client_ip_key(trust_proxy),
                },
                ratelimit::middleware,
            ))
            .layer(from_fn_with_state(
                TimeoutState(timeout),
                timeout_middleware,
            )),
    )
}

fn private(
    router: Router,
    verifier: Option<Arc<Verifier>>,
    limiter: Arc<Limiter>,
    timeout: Duration,
) -> Router {
    router.layer(
        ServiceBuilder::new()
            .layer(from_fn_with_state(AuthState { verifier }, require_auth))
            .layer(from_fn_with_state(
                RateLimitState {
                    limiter,
                    key: user_id_key(),
                },
                ratelimit::middleware,
            ))
            .layer(from_fn_with_state(
                TimeoutState(timeout),
                timeout_middleware,
            )),
    )
}

async fn require_auth(
    State(state): State<AuthState>,
    mut request: Request,
    next: Next,
) -> Response {
    let Some(verifier) = &state.verifier else {
        return error_response(
            &AppError::internal(std::io::Error::other("auth verifier is not configured")),
            None,
        );
    };
    let value = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    let token = authn::bearer(value);
    if token.is_empty() {
        let mut response = error_response(&authn::missing_token(), None);
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        return response;
    }
    match verifier.verify(token) {
        Ok(user) => {
            request.extensions_mut().insert(user);
            next.run(request).await
        }
        Err(error) => {
            let mut response = error_response(&error, None);
            response.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                HeaderValue::from_static("Bearer error=\"invalid_token\""),
            );
            response
        }
    }
}

async fn timeout_middleware(
    State(TimeoutState(duration)): State<TimeoutState>,
    request: Request,
    next: Next,
) -> Response {
    match tokio::time::timeout(duration, next.run(request)).await {
        Ok(response) => response,
        Err(_) => error_response(&upstream_timeout(), None),
    }
}

/// Asks browsers to be strict with our answers.
async fn secure_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(
        "X-Content-Type-Options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("X-Frame-Options", HeaderValue::from_static("DENY"));
    headers.insert(
        "Content-Security-Policy",
        HeaderValue::from_static("default-src 'none'; frame-ancestors 'none'"),
    );
    headers.insert("Referrer-Policy", HeaderValue::from_static("no-referrer"));
    headers.insert(
        "Strict-Transport-Security",
        HeaderValue::from_static("max-age=63072000; includeSubDomains"),
    );
    response
}

/// Caps request bodies at 64 KiB, the proxied ones too.
async fn limit_body(request: Request, next: Next) -> Response {
    let (parts, body) = request.into_parts();
    match to_bytes(body, 64 * 1024).await {
        Ok(bytes) => {
            next.run(Request::from_parts(parts, Body::from(bytes)))
                .await
        }
        Err(_) => error_response(
            &AppError::request(413, "body_too_large", "request body too large"),
            None,
        ),
    }
}

async fn not_found() -> Response {
    error_response(&AppError::not_found().context("route"), None)
}

#[allow(dead_code)]
fn _assert_user(_: User) {}

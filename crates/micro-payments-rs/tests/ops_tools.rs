//! Coverage for the non-core ops tooling: mTLS, metrics, telemetry, debug
//! endpoints, and the example webhook receiver.

use std::{
    collections::BTreeMap,
    net::SocketAddr,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    Router,
    body::Body,
    extract::ConnectInfo,
    http::{Request, StatusCode, header},
    routing::get,
};
use http_body_util::BodyExt as _;
use micro_payments_rs::{
    platform::{
        debug,
        errors::AppError,
        http,
        metrics::{self, CounterVec, HistogramVec},
        micro,
        mtls::{self, Ca, PeerAddr},
        request_context, runtime,
        telemetry::{self, SpanContext},
    },
    webhook::{self, signature},
};
use rust_micro::{
    broker::memory::MemoryBroker, plugins::grpc::GrpcTransport, registry::memory::MemoryRegistry,
    server::HandlerFunc, service::Service as MicroService, transport::TlsOptions,
};
use serde_json::{Value, json};
use tower::ServiceExt as _;
use uuid::Uuid;

fn temp_dir(prefix: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "micro_payments_{prefix}_{}_{}",
        std::process::id(),
        nanos
    ))
}

async fn read_body(response: axum::response::Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

fn http_client(creds: &mtls::Config, addr: SocketAddr) -> Result<reqwest::Client, String> {
    let ca = reqwest::Certificate::from_pem(creds.ca_pem()).map_err(|e| e.to_string())?;
    let mut identity_pem = creds.cert_pem().to_vec();
    identity_pem.push(b'\n');
    identity_pem.extend_from_slice(creds.key_pem());
    let identity = reqwest::Identity::from_pem(&identity_pem).map_err(|e| e.to_string())?;
    reqwest::Client::builder()
        .tls_built_in_root_certs(false)
        .add_root_certificate(ca)
        .identity(identity)
        .resolve("transfer", addr)
        .build()
        .map_err(|e| e.to_string())
}

#[tokio::test]
async fn mtls_allows_only_named_services_with_certificates_from_our_ca() {
    let dir = temp_dir("mtls");
    let ca = Ca::new(Duration::from_secs(3600)).unwrap();
    for name in ["transfer", "gateway", "ops"] {
        ca.write(&dir, name).unwrap();
    }
    let transfer = mtls::Config::load(dir.join("transfer")).unwrap();
    let gateway = mtls::Config::load(dir.join("gateway")).unwrap();
    let ops = mtls::Config::load(dir.join("ops")).unwrap();

    // A plain request has no peer certificate: refused even before TLS.
    async fn who(request: Request<Body>) -> String {
        mtls::peer_from(&request)
    }
    let app = mtls::allow_router(Router::new().route("/", get(who)), &["ops"]);
    let plain = app
        .clone()
        .oneshot(Request::get("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(plain.status(), StatusCode::FORBIDDEN);

    let listener = mtls::TlsListener::bind("127.0.0.1:0", transfer.server_config().unwrap())
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<PeerAddr>(),
        )
        .await
        .unwrap();
    });

    // ops is allowed, and the handler sees its name.
    let client = http_client(&ops, addr).unwrap();
    let response = client
        .get(format!("https://transfer:{}/", addr.port()))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.text().await.unwrap(), "ops");

    // gateway is a real service from our CA, but not allowed here.
    let client = http_client(&gateway, addr).unwrap();
    let response = client
        .get(format!("https://transfer:{}/", addr.port()))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    // No client certificate: the TLS handshake fails.
    let ca_cert = reqwest::Certificate::from_pem(ops.ca_pem()).unwrap();
    let anonymous = reqwest::Client::builder()
        .tls_built_in_root_certs(false)
        .add_root_certificate(ca_cert)
        .resolve("transfer", addr)
        .build()
        .unwrap();
    assert!(
        anonymous
            .get(format!("https://transfer:{}/", addr.port()))
            .send()
            .await
            .is_err()
    );

    // The right name from another CA: refused.
    let other_dir = temp_dir("mtls-other");
    let other = Ca::new(Duration::from_secs(3600)).unwrap();
    other.write(&other_dir, "ops").unwrap();
    let forged = mtls::Config::load(other_dir.join("ops")).unwrap();
    let mut forged_pem = forged.cert_pem().to_vec();
    forged_pem.push(b'\n');
    forged_pem.extend_from_slice(forged.key_pem());
    let client = reqwest::Client::builder()
        .tls_built_in_root_certs(false)
        .add_root_certificate(reqwest::Certificate::from_pem(ops.ca_pem()).unwrap())
        .identity(reqwest::Identity::from_pem(&forged_pem).unwrap())
        .resolve("transfer", addr)
        .build()
        .unwrap();
    assert!(
        client
            .get(format!("https://transfer:{}/", addr.port()))
            .send()
            .await
            .is_err()
    );

    server.abort();
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&other_dir);
}

#[tokio::test]
async fn metrics_render_counters_histograms_gauges_and_http_requests() {
    let suffix = Uuid::new_v4().simple().to_string();
    let counter: Arc<CounterVec> = metrics::counter_vec(
        &format!("test_ops_counter_{suffix}"),
        "A test counter.",
        &["state"],
    );
    counter.inc(&["succeeded"]);
    counter.inc(&["succeeded"]);
    counter.add(&["failed"], 3.0);
    let histogram: Arc<HistogramVec> = metrics::histogram_vec(
        &format!("test_ops_histogram_{suffix}"),
        "A test histogram.",
        &[0.1, 1.0],
        &["kind"],
    );
    histogram.observe(&["fast"], 0.05);
    histogram.observe(&["fast"], 0.5);
    metrics::gauge_func(
        &format!("test_ops_gauge_{suffix}"),
        "A test gauge.",
        &[("pool", "main")],
        || 42.0,
    );

    let text = metrics::render().await;
    assert!(text.contains(&format!(
        "test_ops_counter_{suffix}{{state=\"succeeded\"}} 2"
    )));
    assert!(text.contains(&format!("test_ops_counter_{suffix}{{state=\"failed\"}} 3")));
    assert!(text.contains(&format!(
        "test_ops_histogram_{suffix}_bucket{{kind=\"fast\",le=\"0.1\"}} 1"
    )));
    assert!(text.contains(&format!(
        "test_ops_histogram_{suffix}_bucket{{kind=\"fast\",le=\"1\"}} 2"
    )));
    assert!(text.contains(&format!(
        "test_ops_histogram_{suffix}_bucket{{kind=\"fast\",le=\"+Inf\"}} 2"
    )));
    assert!(text.contains(&format!(
        "test_ops_histogram_{suffix}_count{{kind=\"fast\"}} 2"
    )));
    assert!(text.contains(&format!("test_ops_gauge_{suffix}{{pool=\"main\"}} 42")));

    let route = format!("/v1/items/{suffix}/{{id}}");
    let app = metrics::instrument(Router::new().route(
        &format!("/v1/items/{suffix}/{{id}}"),
        get(|| async { "ok" }),
    ));
    let response = app
        .clone()
        .oneshot(
            Request::get(format!("/v1/items/{suffix}/123"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let _ = route;
    let text = metrics::render().await;
    assert!(
        text.contains(&format!(
            "http_request_duration_seconds_count{{method=\"GET\",route=\"/v1/items/{suffix}/{{id}}\",code=\"200\"}} 1"
        )),
        "{text}"
    );

    let endpoint = metrics::router()
        .oneshot(Request::get("/metrics").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(endpoint.status(), StatusCode::OK);
    assert!(
        endpoint
            .headers()
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("text/plain")
    );
}

#[test]
fn telemetry_traceparent_round_trips_and_rejects_bad_values() {
    let context = SpanContext::new(true);
    let header = context.traceparent();
    assert_eq!(SpanContext::parse(&header), Some(context.clone()));
    let carrier = telemetry::carry(&context);
    assert_eq!(telemetry::extract(&carrier), Some(context));
    assert_eq!(
        SpanContext::parse("00-00000000000000000000000000000000-0000000000000001-01"),
        None
    );
    assert_eq!(
        SpanContext::parse("00-00000000000000000000000000000001-0000000000000000-01"),
        None
    );
    assert_eq!(SpanContext::parse("nonsense"), None);
    let unsampled = SpanContext::new(false);
    assert!(unsampled.traceparent().ends_with("-00"));
    assert!(
        telemetry::setup(telemetry::Options {
            service: "test".to_owned(),
            version: "dev".to_owned(),
            env: "development".to_owned(),
        })
        .is_ok()
    );
}

#[tokio::test]
async fn debug_endpoints_report_process_info_and_profiler_status() {
    let app = debug::router("wallet", "1.2.3");
    let index = app
        .clone()
        .oneshot(
            Request::get("/internal/debug/")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(index.status(), StatusCode::OK);
    let body = read_body(index).await;
    assert_eq!(body["service"], "wallet");
    assert_eq!(body["version"], "1.2.3");
    assert!(body["profiler"].as_str().unwrap().contains("tokio-console"));

    let console = app
        .clone()
        .oneshot(
            Request::get("/internal/debug/tokio-console")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(console.status(), StatusCode::OK);
    let console = read_body(console).await;
    assert!(console.get("enabled").is_some());
    assert!(console.get("hint").is_some() || console.get("addr").is_some());

    let pprof_index = app
        .clone()
        .oneshot(
            Request::get("/internal/debug/pprof/")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(pprof_index.status(), StatusCode::OK);
    let text = String::from_utf8(
        axum::body::to_bytes(pprof_index.into_body(), 4096)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(text.contains("tokio-console"));

    let bad_profile = app
        .clone()
        .oneshot(
            Request::get("/internal/debug/pprof/profile?seconds=0")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_profile.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        read_body(bad_profile).await["error"]["code"],
        "invalid_input"
    );

    let bad_trace = app
        .oneshot(
            Request::get("/internal/debug/pprof/trace?seconds=0")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_trace.status(), StatusCode::BAD_REQUEST);
    assert_eq!(read_body(bad_trace).await["error"]["code"], "invalid_input");
}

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
    let _ = BTreeMap::<String, String>::new();
}

#[tokio::test]
async fn request_context_middleware_sets_ids_traces_and_error_ids() {
    async fn show_trace() -> axum::response::Response {
        let trace = request_context::trace().expect("a trace context");
        http::json_response(
            StatusCode::OK,
            &json!({
                "request_id": request_context::request_id(),
                "trace_id": trace.trace_id_hex(),
                "span_id": trace.span_id_hex(),
            }),
        )
    }
    async fn fail() -> axum::response::Response {
        http::error_response(&AppError::not_found(), None)
    }
    async fn boom() -> axum::response::Response {
        panic!("boom");
    }

    let app = http::observability(
        Router::new()
            .route("/trace", get(show_trace))
            .route("/fail", get(fail))
            .route("/boom", get(boom)),
    );
    let parent = SpanContext::new(true);
    let response = app
        .clone()
        .oneshot(
            Request::get("/trace")
                .header("x-request-id", "req-1")
                .header("traceparent", parent.traceparent())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers().get("x-request-id").unwrap(), "req-1");
    let body = read_body(response).await;
    assert_eq!(body["request_id"], "req-1");
    assert_eq!(body["trace_id"], parent.trace_id_hex());
    assert_ne!(body["span_id"], parent.span_id_hex());

    let response = app
        .clone()
        .oneshot(
            Request::get("/fail")
                .header("x-request-id", "req-2")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(response.headers().get("x-request-id").unwrap(), "req-2");
    assert_eq!(read_body(response).await["error"]["request_id"], "req-2");

    let response = app
        .clone()
        .oneshot(
            Request::get("/trace")
                .header("x-request-id", "bad id")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let generated = response
        .headers()
        .get("x-request-id")
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    assert_ne!(generated, "bad id");
    assert!(http::valid_request_id(&generated));

    let response = app
        .clone()
        .oneshot(
            Request::get("/boom")
                .header("x-request-id", "req-3")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(response.headers().get("x-request-id").unwrap(), "req-3");
    assert_eq!(read_body(response).await["error"]["request_id"], "req-3");

    let response = app
        .oneshot(Request::get("/missing").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(read_body(response).await["error"]["code"], "not_found");
}

#[tokio::test]
async fn mtls_http_client_rewrites_localhost_to_the_server_name() {
    let dir = temp_dir("mtls-client");
    let ca = Ca::new(Duration::from_secs(3600)).unwrap();
    for name in ["auth", "notification"] {
        ca.write(&dir, name).unwrap();
    }
    let auth = mtls::Config::load(dir.join("auth")).unwrap();
    let notification = mtls::Config::load(dir.join("notification")).unwrap();

    let listener = mtls::TlsListener::bind("127.0.0.1:0", auth.server_config().unwrap())
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let app = mtls::allow_router(
        Router::new().route(
            "/",
            get(|request: Request<Body>| async move { mtls::peer_from(&request) }),
        ),
        &["notification"],
    );
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<PeerAddr>(),
        )
        .await
        .unwrap();
    });

    let base_url = format!("https://localhost:{}", addr.port());
    let (url, client) = notification
        .reqwest_client_for("auth", &base_url, Duration::from_secs(2))
        .unwrap();
    assert!(url.starts_with(&format!("https://auth:{}", addr.port())));
    let response = client.get(url).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.text().await.unwrap(), "notification");

    server.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn grpc_authorizer_checks_verified_peer_names() {
    let authorizer = mtls::grpc_authorizer(&[
        ("WalletService", &["gateway"]),
        ("HoldService", &["transfer"]),
    ]);
    let handler = Arc::new(HandlerFunc::new(
        "WalletService.CreateWallet",
        |ctx: rust_micro::Context, _body: rust_micro::bytes::Bytes| async move {
            Ok::<_, rust_micro::Error>(rust_micro::bytes::Bytes::from(
                ctx.value("peer").unwrap_or("").to_owned(),
            ))
        },
    ));
    let wrapped = authorizer(handler);

    let mut gateway = rust_micro::Context::new("1");
    gateway.set_value("Peer", "gateway");
    let body = wrapped
        .handle(gateway, rust_micro::bytes::Bytes::new())
        .await
        .unwrap();
    assert_eq!(&body[..], b"gateway");

    let mut transfer = rust_micro::Context::new("2");
    transfer.set_value("Peer", "transfer");
    let error = wrapped
        .handle(transfer, rust_micro::bytes::Bytes::new())
        .await
        .unwrap_err();
    assert_eq!(error.code, 403);

    let error = wrapped
        .handle(
            rust_micro::Context::new("3"),
            rust_micro::bytes::Bytes::new(),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, 403);
}

#[tokio::test]
async fn grpc_authorizer_prefers_full_endpoint_rules_over_service_rules() {
    let authorizer = mtls::grpc_authorizer(&[
        ("AuthService.GetUser", &["notification"]),
        ("AuthService", &["gateway"]),
    ]);
    let get_user = authorizer(Arc::new(HandlerFunc::new(
        "AuthService.GetUser",
        |_ctx: rust_micro::Context, _body: rust_micro::bytes::Bytes| async move {
            Ok::<_, rust_micro::Error>(rust_micro::bytes::Bytes::new())
        },
    )));
    let register = authorizer(Arc::new(HandlerFunc::new(
        "AuthService.Register",
        |_ctx: rust_micro::Context, _body: rust_micro::bytes::Bytes| async move {
            Ok::<_, rust_micro::Error>(rust_micro::bytes::Bytes::new())
        },
    )));

    let peer = |name: &str| {
        let mut ctx = rust_micro::Context::new("1");
        ctx.set_value("Peer", name);
        ctx
    };

    assert!(
        get_user
            .handle(peer("notification"), rust_micro::bytes::Bytes::new())
            .await
            .is_ok()
    );
    assert_eq!(
        get_user
            .handle(peer("gateway"), rust_micro::bytes::Bytes::new())
            .await
            .unwrap_err()
            .code,
        403
    );
    assert!(
        register
            .handle(peer("gateway"), rust_micro::bytes::Bytes::new())
            .await
            .is_ok()
    );
    assert_eq!(
        register
            .handle(peer("notification"), rust_micro::bytes::Bytes::new())
            .await
            .unwrap_err()
            .code,
        403
    );
}

#[tokio::test]
async fn grpc_mtls_transport_passes_peer_and_enforces_authorizer() {
    let dir = temp_dir("grpc-mtls");
    let ca = Ca::new(Duration::from_secs(3600)).unwrap();
    for name in ["localhost", "gateway", "transfer"] {
        ca.write(&dir, name).unwrap();
    }
    let server_creds = mtls::Config::load(dir.join("localhost")).unwrap();
    let gateway_creds = mtls::Config::load(dir.join("gateway")).unwrap();
    let transfer_creds = mtls::Config::load(dir.join("transfer")).unwrap();

    let server_tls = TlsOptions {
        certificate_pem: Some(server_creds.cert_pem().to_vec()),
        private_key_pem: Some(server_creds.key_pem().to_vec()),
        client_ca_pem: Some(server_creds.ca_pem().to_vec()),
        ..Default::default()
    };
    let authorizer = mtls::grpc_authorizer(&[("WalletService", &["gateway"])]);
    let registry = Arc::new(MemoryRegistry::new());
    let config = rust_micro::cmd::Config {
        server_address: "127.0.0.1:0".to_owned(),
        ..Default::default()
    };
    let service = MicroService::builder()
        .name("wallet-mtls-test")
        .registry(registry.clone())
        .broker(Arc::new(MemoryBroker::new()))
        .transport(Arc::new(GrpcTransport::with_tls(server_tls)))
        .wrap_handler(authorizer)
        .from_config(config.clone())
        .build()
        .unwrap();
    service
        .server()
        .handle(Arc::new(HandlerFunc::new(
            "WalletService.CreateWallet",
            |ctx: rust_micro::Context, _body: rust_micro::bytes::Bytes| async move {
                Ok::<_, rust_micro::Error>(rust_micro::bytes::Bytes::from(
                    ctx.value("peer").unwrap_or("").to_owned(),
                ))
            },
        )))
        .unwrap();
    service.start().await.unwrap();

    let gateway = micro::grpc_client(
        &config,
        registry.clone(),
        micro::grpc_client_transport(Some(&gateway_creds), Some("localhost")),
        Duration::from_secs(3),
    );
    let mut ctx = rust_micro::Context::new("req-1");
    ctx.set_value("Peer", "transfer");
    ctx.set_value("Micro-Peer", "transfer");
    let body = gateway
        .call_raw(
            &ctx,
            "wallet-mtls-test",
            "WalletService.CreateWallet",
            rust_micro::bytes::Bytes::new(),
            rust_micro::codec::CONTENT_TYPE_PROTO,
        )
        .await
        .unwrap();
    assert_eq!(&body[..], b"gateway");
    let body = gateway
        .call_raw(
            &ctx,
            "wallet-mtls-test",
            "WalletService.CreateWallet",
            rust_micro::bytes::Bytes::new(),
            rust_micro::codec::CONTENT_TYPE_PROTO,
        )
        .await
        .unwrap();
    assert_eq!(&body[..], b"gateway");

    let transfer = micro::grpc_client(
        &config,
        registry.clone(),
        micro::grpc_client_transport(Some(&transfer_creds), Some("localhost")),
        Duration::from_secs(3),
    );
    let error = transfer
        .call_raw(
            &ctx,
            "wallet-mtls-test",
            "WalletService.CreateWallet",
            rust_micro::bytes::Bytes::new(),
            rust_micro::codec::CONTENT_TYPE_PROTO,
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, 403);

    service.stop().await.unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn runtime_serve_attaches_connect_info_and_shuts_down() {
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = probe.local_addr().unwrap();
    drop(probe);

    let app = Router::new().route(
        "/",
        get(|ConnectInfo(addr): ConnectInfo<SocketAddr>| async move { addr.to_string() }),
    );
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        runtime::serve(&addr.to_string(), app, Duration::from_secs(2), async move {
            let _ = stop_rx.await;
        })
        .await
        .unwrap();
    });

    let client = reqwest::Client::new();
    let mut response = None;
    for _ in 0..50 {
        if let Ok(resp) = client.get(format!("http://{addr}/")).send().await {
            response = Some(resp);
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let response = response.expect("the server answered");
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    let peer = response.text().await.unwrap();
    assert!(peer.starts_with("127.0.0.1:"), "{peer}");

    let _ = stop_tx.send(());
    tokio::time::timeout(Duration::from_secs(3), task)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn runtime_serve_tls_attaches_peer_info() {
    let dir = temp_dir("serve-tls");
    let ca = Ca::new(Duration::from_secs(3600)).unwrap();
    for name in ["localhost", "ops"] {
        ca.write(&dir, name).unwrap();
    }
    let server = mtls::Config::load(dir.join("localhost")).unwrap();
    let ops = mtls::Config::load(dir.join("ops")).unwrap();

    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = probe.local_addr().unwrap();
    drop(probe);

    let app = mtls::allow_router(
        Router::new().route(
            "/",
            get(|request: Request<Body>| async move { mtls::peer_from(&request) }),
        ),
        &["ops"],
    );
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        runtime::serve_tls(
            &addr.to_string(),
            app,
            server.server_config().unwrap(),
            Duration::from_secs(2),
            async move {
                let _ = stop_rx.await;
            },
        )
        .await
        .unwrap();
    });

    let base_url = format!("https://localhost:{}", addr.port());
    let (url, client) = ops
        .reqwest_client_for("localhost", &base_url, Duration::from_secs(2))
        .unwrap();
    let mut response = None;
    for _ in 0..50 {
        if let Ok(resp) = client.get(&url).send().await {
            response = Some(resp);
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let response = response.expect("the TLS server answered");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.text().await.unwrap(), "ops");

    let _ = stop_tx.send(());
    tokio::time::timeout(Duration::from_secs(3), task)
        .await
        .unwrap()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

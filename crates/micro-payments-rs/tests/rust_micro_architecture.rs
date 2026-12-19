//! Coverage for the rust-micro service runtime: registry discovery, JSON RPC
//! over the gRPC transport, handler wrappers, and web service hosting.

mod common;
use common::Signer;

use std::{sync::Arc, time::Duration};

use axum::{
    Router,
    body::Body,
    extract::ConnectInfo,
    http::{Request, StatusCode},
    routing::{get, post},
};
use base64::Engine as _;
use chrono::Utc;
use micro_payments_rs::{
    gateway::{self, GatewayConfig},
    notification::{AuthRpcUsers, Users as _, is_permanent},
    platform::{authn::Verifier, errors::AppError, micro},
    proto::generated::{
        auth::v1 as pb,
        services::{AuthServiceClient, AuthServiceService, register_auth_service},
    },
};
use rust_micro::{
    cmd::Config as MicroConfig,
    registry::{Registry, memory::MemoryRegistry},
    service::Service as MicroService,
};
use serde::{Deserialize, Serialize};
use tower::ServiceExt as _;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct EchoRequest {
    message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct EchoResponse {
    message: String,
    request_id: String,
}

async fn start_echo(config: &MicroConfig, registry: Arc<MemoryRegistry>) -> MicroService {
    let service = micro::grpc_service(
        config,
        "echo",
        "1.0.0",
        "127.0.0.1:0",
        registry,
        micro::grpc_server_transport(None),
        vec![micro::context_wrapper()],
    )
    .unwrap();
    service
        .server()
        .handle(micro::json_handler(
            "Echo.Say",
            |ctx, request: EchoRequest| async move {
                let request_id = ctx.value("x-request-id").unwrap_or("").to_owned();
                Ok::<_, rust_micro::Error>(EchoResponse {
                    message: request.message,
                    request_id,
                })
            },
        ))
        .unwrap();
    service.start().await.unwrap();
    service
}

#[tokio::test]
async fn json_rpc_service_registers_and_calls_through_the_registry() {
    let registry = Arc::new(MemoryRegistry::new());
    let config = MicroConfig {
        server_address: "127.0.0.1:0".to_owned(),
        ..MicroConfig::default()
    };
    let service = start_echo(&config, registry.clone()).await;

    let client = micro::grpc_client(
        &config,
        registry.clone(),
        micro::grpc_client_transport(None, None),
        Duration::from_secs(2),
    );
    let mut ctx = rust_micro::Context::new("req-1");
    ctx.set_value("x-request-id", "req-1");
    let response: EchoResponse = client
        .call_with_context(
            &ctx,
            "echo",
            "Echo.Say",
            &EchoRequest {
                message: "hello".to_owned(),
            },
        )
        .await
        .unwrap();
    assert_eq!(response.message, "hello");
    assert_eq!(response.request_id, "req-1");
    assert_eq!(ctx.response_value("x-request-id").as_deref(), Some("req-1"));

    let listed = registry.get_service("echo").await.unwrap();
    assert!(
        listed
            .endpoints
            .iter()
            .any(|endpoint| endpoint.name == "Echo.Say")
    );
    service.stop().await.unwrap();
}

#[tokio::test]
async fn grpc_client_falls_back_when_registry_has_no_service() {
    let config = MicroConfig {
        server_address: "127.0.0.1:0".to_owned(),
        ..MicroConfig::default()
    };
    let registry = Arc::new(MemoryRegistry::new());
    let service = start_echo(&config, registry).await;
    let address = service.server().address().unwrap();
    let fallback = Arc::new(micro::FallbackRegistry::new(
        Arc::new(MemoryRegistry::new()),
        [("echo".to_owned(), address)],
    ));
    let client = micro::grpc_client(
        &config,
        fallback,
        micro::grpc_client_transport(None, None),
        Duration::from_secs(2),
    );

    let response: EchoResponse = client
        .call_with_context(
            &rust_micro::Context::new("fallback"),
            "echo",
            "Echo.Say",
            &EchoRequest {
                message: "fallback".to_owned(),
            },
        )
        .await
        .unwrap();
    assert_eq!(response.message, "fallback");
    service.stop().await.unwrap();
}

#[tokio::test]
async fn fallback_registry_uses_the_configured_address() {
    let registry = Arc::new(MemoryRegistry::new());
    let fallback = micro::FallbackRegistry::new(
        registry,
        [("wallet".to_owned(), "dns:///127.0.0.1:9081".to_owned())],
    );
    let found = fallback.get_service("wallet").await.unwrap();
    assert_eq!(found.name, "wallet");
    assert_eq!(found.nodes[0].address, "127.0.0.1:9081");
    assert!(fallback.get_service("missing").await.is_err());
}

#[tokio::test]
async fn web_service_serves_connect_info_and_registers() {
    let registry = Arc::new(MemoryRegistry::new());
    let router = Router::new().route(
        "/",
        get(|ConnectInfo(addr): ConnectInfo<std::net::SocketAddr>| async move { addr.to_string() }),
    );
    let service = micro::web_service("echo-web", "1.0.0", "127.0.0.1:0", router, registry.clone());
    service.start().await.unwrap();
    let address = service.address().unwrap();
    let client = reqwest::Client::new();
    let response = client
        .get(format!("http://{address}/"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.text().await.unwrap();
    assert!(body.starts_with("127.0.0.1:"));

    let listed = registry.get_service("echo-web").await.unwrap();
    assert_eq!(listed.nodes[0].address, address);
    service.stop().await.unwrap();
}

#[tokio::test]
async fn web_service_stop_finishes_in_flight_requests() {
    let entered = Arc::new(tokio::sync::Barrier::new(2));
    let release = Arc::new(tokio::sync::Notify::new());
    let route_entered = Arc::clone(&entered);
    let route_release = Arc::clone(&release);
    let router = Router::new().route(
        "/slow",
        get(move || {
            let entered = Arc::clone(&route_entered);
            let release = Arc::clone(&route_release);
            async move {
                entered.wait().await;
                release.notified().await;
                "finished"
            }
        }),
    );
    let registry = Arc::new(MemoryRegistry::new());
    let service = micro::web_service("echo-slow", "1.0.0", "127.0.0.1:0", router, registry)
        .with_shutdown_timeout(Duration::from_secs(2));
    service.start().await.unwrap();
    let address = service.address().unwrap();
    let request = tokio::spawn(async move {
        reqwest::Client::new()
            .get(format!("http://{address}/slow"))
            .header(reqwest::header::CONNECTION, "close")
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap()
    });
    entered.wait().await;

    let release_task = {
        let release = Arc::clone(&release);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            release.notify_one();
        })
    };
    service.stop().await.unwrap();
    assert_eq!(request.await.unwrap(), "finished");
    release_task.await.unwrap();
}

#[tokio::test]
async fn gateway_http_proxy_resolves_services_through_the_registry() {
    let registry = Arc::new(MemoryRegistry::new());
    let upstream = Router::new().route(
        "/v1/transfers",
        post(|| async { (StatusCode::OK, "from registry") }),
    );
    let service = micro::web_service(
        "transfer",
        "1.0.0",
        "127.0.0.1:0",
        upstream,
        registry.clone(),
    );
    service.start().await.unwrap();
    let signer = Signer::from_pem(&key_pem(), Duration::from_secs(900)).unwrap();
    let verifier = Verifier::from_public_key(signer.public_key()).unwrap();
    let auth_token = signer.issue(Uuid::new_v4(), Utc::now(), &[]).unwrap();

    let gateway = gateway::new(GatewayConfig {
        transfers: Some("http://127.0.0.1:1".parse().unwrap()),
        registry: Some(registry as Arc<dyn Registry>),
        verifier: Some(verifier),
        ..Default::default()
    });
    let response = gateway
        .oneshot(
            Request::post("/v1/transfers")
                .header("authorization", format!("Bearer {auth_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(&body[..], b"from registry");
    service.stop().await.unwrap();
}

fn key_pem() -> Vec<u8> {
    let mut der = vec![
        0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04,
        0x20,
    ];
    der.extend(std::iter::repeat_n(7_u8, 32));
    let body = base64::engine::general_purpose::STANDARD.encode(der);
    format!("-----BEGIN PRIVATE KEY-----\n{body}\n-----END PRIVATE KEY-----\n").into_bytes()
}

struct FakeAuth {
    known: Uuid,
    missing: Uuid,
}

#[rust_micro::async_trait]
impl AuthServiceService for FakeAuth {
    async fn register(
        &self,
        _ctx: rust_micro::Context,
        _request: pb::RegisterRequest,
    ) -> rust_micro::Result<pb::RegisterResponse> {
        Err(micro::app_error(
            AppError::internal(std::io::Error::other("unused")),
            "auth",
        ))
    }

    async fn login(
        &self,
        _ctx: rust_micro::Context,
        _request: pb::LoginRequest,
    ) -> rust_micro::Result<pb::LoginResponse> {
        Err(micro::app_error(
            AppError::internal(std::io::Error::other("unused")),
            "auth",
        ))
    }

    async fn refresh(
        &self,
        _ctx: rust_micro::Context,
        _request: pb::RefreshRequest,
    ) -> rust_micro::Result<pb::RefreshResponse> {
        Err(micro::app_error(
            AppError::internal(std::io::Error::other("unused")),
            "auth",
        ))
    }

    async fn logout(
        &self,
        _ctx: rust_micro::Context,
        _request: pb::LogoutRequest,
    ) -> rust_micro::Result<pb::LogoutResponse> {
        Err(micro::app_error(
            AppError::internal(std::io::Error::other("unused")),
            "auth",
        ))
    }

    async fn me(
        &self,
        _ctx: rust_micro::Context,
        _request: pb::MeRequest,
    ) -> rust_micro::Result<pb::MeResponse> {
        Err(micro::app_error(
            AppError::internal(std::io::Error::other("unused")),
            "auth",
        ))
    }

    async fn get_user(
        &self,
        _ctx: rust_micro::Context,
        request: pb::GetUserRequest,
    ) -> rust_micro::Result<pb::GetUserResponse> {
        match Uuid::parse_str(&request.id) {
            Ok(id) if id == self.known => Ok(pb::GetUserResponse {
                user: Some(pb::User {
                    id: id.to_string(),
                    email: "alice@example.com".to_owned(),
                    created_at: Some(prost_types::Timestamp {
                        seconds: 1,
                        nanos: 0,
                    }),
                }),
            }),
            Ok(id) if id == self.missing => Err(micro::app_error(AppError::not_found(), "auth")),
            _ => Err(micro::app_error(
                AppError::internal(std::io::Error::other("broken")),
                "auth",
            )),
        }
    }
}

#[tokio::test]
async fn auth_rpc_users_calls_the_registered_auth_service() {
    let known = Uuid::from_u128(1);
    let missing = Uuid::from_u128(2);
    let broken = Uuid::from_u128(3);
    let registry = Arc::new(MemoryRegistry::new());
    let config = MicroConfig {
        server_address: "127.0.0.1:0".to_owned(),
        ..MicroConfig::default()
    };
    let service = micro::grpc_service(
        &config,
        "auth",
        "1.0.0",
        "127.0.0.1:0",
        registry.clone(),
        micro::grpc_server_transport(None),
        vec![micro::context_wrapper()],
    )
    .unwrap();
    register_auth_service(service.server(), Arc::new(FakeAuth { known, missing })).unwrap();
    service.start().await.unwrap();
    let client = AuthServiceClient::new(
        micro::grpc_client(
            &config,
            registry,
            micro::grpc_client_transport(None, None),
            Duration::from_secs(2),
        ),
        "auth",
    );
    let users = AuthRpcUsers::new(client);

    assert_eq!(users.email(known).await.unwrap(), "alice@example.com");
    assert!(is_permanent(&users.email(missing).await.unwrap_err()));
    assert!(!is_permanent(&users.email(broken).await.unwrap_err()));
    service.stop().await.unwrap();
}

#[tokio::test]
async fn json_handler_maps_application_errors_to_micro_errors() {
    let handler = micro::json_handler("Echo.Fail", |_ctx, _request: EchoRequest| async move {
        Err::<EchoResponse, _>(micro::app_error(AppError::forbidden(), "echo"))
    });
    let error = handler
        .handle(
            rust_micro::Context::new("1"),
            rust_micro::bytes::Bytes::from_static(b"{\"message\":\"x\"}"),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, 403);
}

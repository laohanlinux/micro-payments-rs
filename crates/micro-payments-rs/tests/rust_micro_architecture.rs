//! Coverage for the rust-micro service runtime: fallback discovery and web
//! service hosting.

use std::{sync::Arc, time::Duration};

use axum::{Router, extract::ConnectInfo, http::StatusCode, routing::get};
use micro_payments_rs::platform::micro;
use rust_micro::{
    registry::{Registry, memory::MemoryRegistry},
    web::Service as WebService,
};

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
    let service = WebService::new("echo-web", router)
        .with_registry(registry.clone())
        .with_version("1.0.0")
        .with_address("127.0.0.1:0");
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
    let service = WebService::new("echo-slow", router)
        .with_registry(registry)
        .with_version("1.0.0")
        .with_address("127.0.0.1:0")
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

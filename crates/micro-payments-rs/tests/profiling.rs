//! Coverage for the tokio-console profiling server and task trace endpoint.

use std::time::Duration;

use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt as _;
use micro_payments_rs::platform::{config::LogFormat, debug, profiling, runtime};
use serde_json::Value;
use tower::ServiceExt as _;

#[tokio::test]
async fn tokio_console_listens_and_debug_reports_the_address() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let expected = addr.to_string();
    // SAFETY: this test binary has a single test, so no other test reads or
    // writes the environment concurrently.
    unsafe {
        std::env::set_var("TOKIO_CONSOLE_BIND", &expected);
    }

    runtime::init_logging(tracing::Level::INFO, LogFormat::Text);
    assert_eq!(profiling::tokio_console_addr(), Some(expected.as_str()));

    let mut listening = false;
    for _ in 0..100 {
        if tokio::net::TcpStream::connect(addr).await.is_ok() {
            listening = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(listening, "tokio-console did not bind {expected}");

    // Speak the tokio-console gRPC protocol and confirm task updates flow.
    let mut client = console_api::instrument::instrument_client::InstrumentClient::connect(
        format!("http://{expected}"),
    )
    .await
    .unwrap();
    let mut updates = client
        .watch_updates(console_api::instrument::InstrumentRequest {})
        .await
        .unwrap()
        .into_inner();
    let mut saw_tasks = false;
    for _ in 0..5 {
        let update = tokio::time::timeout(Duration::from_secs(2), updates.message())
            .await
            .unwrap()
            .unwrap()
            .expect("tokio-console update stream ended");
        if let Some(task_update) = update.task_update
            && (!task_update.new_tasks.is_empty() || !task_update.stats_update.is_empty())
        {
            saw_tasks = true;
            break;
        }
    }
    assert!(saw_tasks, "tokio-console stream had no task updates");

    let app = debug::router("wallet", "1.2.3");
    let response = app
        .clone()
        .oneshot(
            Request::get("/internal/debug/tokio-console")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["enabled"], true);
    assert_eq!(body["addr"], expected);

    let index = app
        .oneshot(
            Request::get("/internal/debug/")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let index: Value =
        serde_json::from_slice(&index.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(index["tokio_console"], expected);

    let task = tokio::spawn(async {
        tokio::time::sleep(Duration::from_secs(5)).await;
    });
    let trace = debug::router("wallet", "1.2.3")
        .oneshot(
            Request::get("/internal/debug/pprof/trace?seconds=1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    task.abort();
    assert_eq!(trace.status(), StatusCode::OK);
    assert_eq!(
        trace
            .headers()
            .get(axum::http::header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap(),
        "text/plain; charset=utf-8"
    );
    let text = String::from_utf8(
        trace
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(text.starts_with("Tasks ("), "unexpected trace view: {text}");
    for column in [
        "Warn", "ID", "State", "Name", "Total", "Busy", "Sched", "Idle", "Polls", "Kind",
        "Location", "Fields",
    ] {
        assert!(text.contains(column), "trace view missing {column}: {text}");
    }
    assert!(
        text.lines().any(|line| line.contains("IDLE")
            || line.contains("RUNNING")
            || line.contains("SCHED")
            || line.contains("DONE")),
        "trace view did not include any tasks: {text}"
    );
    assert!(
        text.contains("target="),
        "trace view did not include task fields: {text}"
    );
}

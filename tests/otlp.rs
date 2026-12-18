//! OTLP/HTTP JSON exporter coverage.

use std::sync::Arc;

use axum::{
    Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::post,
};
use micro_payments_rs::platform::telemetry::{self, Options, SpanContext, SpanKind, SpanStatus};
use serde_json::Value;
use tokio::sync::Mutex;

type Captured = Arc<Mutex<Option<(HeaderMap, Vec<u8>)>>>;

async fn collect(State(captured): State<Captured>, headers: HeaderMap, body: Bytes) -> StatusCode {
    *captured.lock().await = Some((headers, body.to_vec()));
    StatusCode::OK
}

#[tokio::test]
async fn otlp_exporter_posts_batched_json_spans_to_v1_traces() {
    let captured: Captured = Arc::new(Mutex::new(None));
    let app = Router::new()
        .route("/v1/traces", post(collect))
        .with_state(captured.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    // This test binary has a single test, so changing the process environment
    // is not racing with another test.
    unsafe {
        std::env::set_var("OTEL_EXPORTER_OTLP_ENDPOINT", format!("http://{addr}"));
        std::env::set_var("OTEL_EXPORTER_OTLP_TRACES_TIMEOUT", "2000");
        std::env::set_var("OTEL_EXPORTER_OTLP_HEADERS", "x-test-header=exported");
    }

    let shutdown = telemetry::setup(Options {
        service: "otlp-test".to_owned(),
        version: "1.2.3".to_owned(),
        env: "development".to_owned(),
    })
    .unwrap();

    let parent = SpanContext::new(true);
    let child = parent.child();
    let mut span = telemetry::Span::start(
        "GET /v1/things",
        SpanKind::Server,
        &child,
        Some(parent.span_id),
    );
    span.set_attribute("http.response.status_code", "200");
    span.set_status(SpanStatus::Ok);
    span.finish();
    shutdown.shutdown().await;

    let (headers, body) = captured
        .lock()
        .await
        .take()
        .expect("the exporter posted spans");
    assert!(
        headers
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .starts_with("application/json")
    );
    assert_eq!(
        headers
            .get("x-test-header")
            .and_then(|value| value.to_str().ok()),
        Some("exported")
    );
    let payload: Value = serde_json::from_slice(&body).unwrap();
    let resource = &payload["resourceSpans"][0]["resource"];
    let resource_attributes = resource["attributes"].as_array().unwrap();
    assert!(resource_attributes.iter().any(|attribute| {
        attribute["key"] == "service.name" && attribute["value"]["stringValue"] == "otlp-test"
    }));
    let spans = payload["resourceSpans"][0]["scopeSpans"][0]["spans"]
        .as_array()
        .unwrap();
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0]["name"], "GET /v1/things");
    assert_eq!(spans[0]["traceId"], child.trace_id_hex());
    assert_eq!(spans[0]["spanId"], child.span_id_hex());
    assert_eq!(spans[0]["parentSpanId"], parent.span_id_hex());
    assert_eq!(spans[0]["kind"], 2);
    assert_eq!(spans[0]["status"]["code"], 1);
    assert!(
        spans[0]["startTimeUnixNano"]
            .as_str()
            .unwrap()
            .parse::<u64>()
            .unwrap()
            > 0
    );
    let attributes = spans[0]["attributes"].as_array().unwrap();
    assert!(attributes.iter().any(|attribute| {
        attribute["key"] == "http.response.status_code"
            && attribute["value"]["stringValue"] == "200"
    }));

    server.abort();
}

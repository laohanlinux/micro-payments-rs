//! Debug endpoints for our ops tools, served behind mTLS on the internal
//! port. CPU profiles use pprof-rs; task traces use tokio-console.

use std::collections::HashMap;

use axum::{
    Router,
    body::Body,
    extract::Query,
    http::{
        StatusCode,
        header::{CONTENT_DISPOSITION, CONTENT_TYPE},
    },
    response::Response,
    routing::get,
};
use serde_json::json;

use crate::platform::{
    errors::AppError,
    http::{error_response, json_response},
    profiling,
};

const DEFAULT_PROFILE_SECONDS: u64 = 30;
const DEFAULT_TRACE_SECONDS: u64 = 1;
const MAX_PROFILE_SECONDS: u64 = 300;

/// Builds the debug router for `service`.
pub fn router(service: &'static str, version: &'static str) -> Router {
    Router::new()
        .route(
            "/internal/debug/",
            get(move || async move {
                json_response(
                    StatusCode::OK,
                    &json!({
                        "service": service,
                        "version": version,
                        "pid": std::process::id(),
                        "profiler": "pprof CPU profiles; tokio-console task traces",
                        "cpu_profile": "/internal/debug/pprof/profile?seconds=30",
                        "task_trace": "/internal/debug/pprof/trace?seconds=1",
                        "tokio_console": profiling::tokio_console_addr(),
                    }),
                )
            }),
        )
        .route(
            "/internal/debug/pprof/",
            get(|| async {
                (
                    StatusCode::OK,
                    [(CONTENT_TYPE, "text/plain; charset=utf-8")],
                    "CPU profile (pprof protobuf, gzip): /internal/debug/pprof/profile?seconds=30\n\
                     Task trace (tokio-console task view): /internal/debug/pprof/trace?seconds=1\n",
                )
            }),
        )
        .route("/internal/debug/pprof/profile", get(profile))
        .route("/internal/debug/pprof/trace", get(trace))
        .route("/internal/debug/tokio-console", get(tokio_console))
}

async fn profile(Query(params): Query<HashMap<String, String>>) -> Response {
    let seconds = match profile_seconds(params.get("seconds").map(String::as_str)) {
        Ok(seconds) => seconds,
        Err(error) => return error_response(&error, None),
    };
    match profiling::cpu_profile(seconds).await {
        Ok(body) => Response::builder()
            .status(StatusCode::OK)
            .header(CONTENT_TYPE, "application/octet-stream")
            .header(CONTENT_DISPOSITION, "attachment; filename=\"profile\"")
            .header("x-content-type-options", "nosniff")
            .body(Body::from(body))
            .unwrap_or_else(|error| error_response(&AppError::internal(error), None)),
        Err(error) => error_response(&error, None),
    }
}

async fn trace(Query(params): Query<HashMap<String, String>>) -> Response {
    let seconds = match parse_seconds(
        params.get("seconds").map(String::as_str),
        DEFAULT_TRACE_SECONDS,
    ) {
        Ok(seconds) => seconds,
        Err(error) => return error_response(&error, None),
    };
    let body = match profiling::task_trace(seconds).await {
        Ok(body) => body,
        Err(error) => return error_response(&error, None),
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "text/plain; charset=utf-8")
        .header("x-content-type-options", "nosniff")
        .body(Body::from(body))
        .unwrap_or_else(|error| error_response(&AppError::internal(error), None))
}

fn profile_seconds(raw: Option<&str>) -> Result<u64, AppError> {
    parse_seconds(raw, DEFAULT_PROFILE_SECONDS)
}

fn parse_seconds(raw: Option<&str>, default: u64) -> Result<u64, AppError> {
    let Some(raw) = raw else {
        return Ok(default);
    };
    let value: u64 = raw.trim().parse().map_err(|_| {
        AppError::request(400, "invalid_input", "seconds must be a positive integer")
    })?;
    if value == 0 {
        return Err(AppError::request(
            400,
            "invalid_input",
            "seconds must be a positive integer",
        ));
    }
    if value > MAX_PROFILE_SECONDS {
        return Err(AppError::request(
            400,
            "invalid_input",
            format!("seconds must be at most {MAX_PROFILE_SECONDS}"),
        ));
    }
    Ok(value)
}

async fn tokio_console() -> Response {
    match profiling::tokio_console_addr() {
        Some(addr) => json_response(
            StatusCode::OK,
            &json!({
                "enabled": true,
                "addr": addr,
                "protocol": "grpc",
                "command": format!("tokio-console http://{addr}"),
            }),
        ),
        None => json_response(
            StatusCode::OK,
            &json!({
                "enabled": false,
                "hint": "tokio-console is not running; check TOKIO_CONSOLE_ENABLE is not 0 and the service initialized logging",
            }),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_seconds_defaults_and_validates() {
        assert_eq!(profile_seconds(None).unwrap(), 30);
        assert_eq!(profile_seconds(Some("1")).unwrap(), 1);
        assert_eq!(profile_seconds(Some(" 300 ")).unwrap(), 300);
        assert_eq!(profile_seconds(Some("0")).unwrap_err().status(), 400);
        assert_eq!(profile_seconds(Some("-1")).unwrap_err().status(), 400);
        assert_eq!(profile_seconds(Some("301")).unwrap_err().status(), 400);
        assert_eq!(profile_seconds(Some("soon")).unwrap_err().status(), 400);
        assert_eq!(parse_seconds(None, DEFAULT_TRACE_SECONDS).unwrap(), 1);
        assert_eq!(parse_seconds(Some("2"), DEFAULT_TRACE_SECONDS).unwrap(), 2);
    }
}

//! HTTP plumbing shared by every service: JSON bodies, strict decoding, and
//! one consistent mapping from application errors to responses.

use std::{collections::BTreeMap, panic::AssertUnwindSafe, time::Instant};

use axum::{
    Router,
    body::Body,
    extract::{MatchedPath, Request},
    middleware::{Next, from_fn},
    response::Response,
};
use futures_util::FutureExt as _;
use http::{HeaderValue, StatusCode, header, header::CONTENT_TYPE};
use serde::{Serialize, de::DeserializeOwned};
use tower::ServiceBuilder;
use tracing::Instrument as _;

use crate::platform::{
    errors::{AppError, ErrorKind},
    request_context::{self, RequestContext},
    telemetry::{self, SpanContext, SpanKind, SpanStatus},
};

/// Request bodies are tiny; the cap stops a client making us read a huge one.
pub const MAX_BODY_BYTES: usize = 1 << 20;
pub const REQUEST_ID_HEADER: &str = "X-Request-ID";

/// The validated request ID, carried to the proxy and downstream calls.
#[derive(Clone, Debug)]
pub struct RequestId(pub String);

/// The request's trace context, carried to the proxy and downstream calls.
#[derive(Clone, Debug)]
pub struct TraceContext(pub SpanContext);

#[derive(Serialize)]
struct ErrorBody<'a> {
    error: ErrorDetail<'a>,
}

#[derive(Serialize)]
struct ErrorDetail<'a> {
    code: &'a str,
    message: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    request_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fields: Option<&'a BTreeMap<String, String>>,
}

/// Sends `value` as JSON with `status`, ending with a newline like the Go services.
pub fn json_response<T: Serialize>(status: StatusCode, value: &T) -> Response {
    match serde_json::to_vec(value) {
        Ok(mut body) => {
            body.push(b'\n');
            build(status, body)
        }
        Err(error) => error_response(&AppError::internal(error), None),
    }
}

/// Sends CSV records as an attachment, never cached.
pub fn csv_response(records: Vec<Vec<String>>, filename: &str) -> Response {
    let mut body = String::new();
    for record in records {
        body.push_str(
            &record
                .iter()
                .map(|field| csv_field(field))
                .collect::<Vec<_>>()
                .join(","),
        );
        body.push('\n');
    }
    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "text/csv; charset=utf-8")
        .header(
            header::CONTENT_DISPOSITION,
            HeaderValue::from_str(&format!("attachment; filename=\"{filename}\""))
                .expect("a date-based filename is a valid header"),
        )
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(body))
        .expect("a valid response")
}

fn csv_field(field: &str) -> String {
    let needs_quotes = field.contains([',', '"', '\r', '\n'])
        || field
            .chars()
            .next()
            .is_some_and(|first| first == ' ' || first == '\t');
    if needs_quotes {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_owned()
    }
}

/// The JSON error response every service sends.
pub fn error_response(error: &AppError, request_id: Option<&str>) -> Response {
    let status = StatusCode::from_u16(error.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let message = if matches!(error.kind(), ErrorKind::Internal) {
        tracing::error!(error = %error, "request failed");
        "internal server error"
    } else {
        error.message()
    };
    let request_id = request_id
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            let current = request_context::request_id();
            (!current.is_empty()).then_some(current)
        });
    let body = ErrorBody {
        error: ErrorDetail {
            code: error.code(),
            message,
            request_id: request_id.as_deref(),
            fields: error.fields(),
        },
    };
    json_response(status, &body)
}

fn build(status: StatusCode, body: Vec<u8>) -> Response {
    Response::builder()
        .status(status)
        .header(CONTENT_TYPE, "application/json")
        .body(Body::from(body))
        .expect("a response with valid headers")
}

/// Decodes one strict JSON value: at most 1 MiB, no unknown fields, no trailing data.
pub fn decode_json<T: DeserializeOwned>(body: &[u8]) -> Result<T, AppError> {
    if body.len() > MAX_BODY_BYTES {
        return Err(AppError::request(
            413,
            "body_too_large",
            format!("body must be at most {MAX_BODY_BYTES} bytes"),
        ));
    }
    if body.iter().all(u8::is_ascii_whitespace) {
        return Err(bad_request("body must not be empty"));
    }

    let mut deserializer = serde_json::Deserializer::from_slice(body);
    let value = serde_path_to_error::deserialize(&mut deserializer)
        .map_err(|error| json_error(error, body))?;
    deserializer
        .end()
        .map_err(|_| bad_request("body must contain a single JSON value"))?;
    Ok(value)
}

fn json_error(error: serde_path_to_error::Error<serde_json::Error>, body: &[u8]) -> AppError {
    let path = error.path().to_string();
    let inner = error.into_inner();
    let message = inner.to_string();

    if inner.is_eof() {
        return bad_request("malformed JSON");
    }
    if let Some(rest) = message.strip_prefix("unknown field `")
        && let Some((field, _)) = rest.split_once('`')
    {
        return bad_request(&format!("unknown field \"{field}\""));
    }
    if message.starts_with("invalid type") || message.starts_with("invalid value") {
        let expected = expected_type(&message).unwrap_or("value");
        return bad_request(&format!("field \"{path}\" must be of type {expected}"));
    }
    if inner.is_syntax() {
        let offset = byte_offset(body, inner.line(), inner.column());
        return bad_request(&format!("malformed JSON at byte {offset}"));
    }
    if inner.is_data() {
        return bad_request("invalid JSON body");
    }
    bad_request("malformed JSON")
}

fn expected_type(message: &str) -> Option<&str> {
    let expected = message
        .rsplit_once("expected ")?
        .1
        .split_whitespace()
        .next()?;
    let expected = expected
        .trim_end_matches(|character: char| !character.is_ascii_alphanumeric() && character != '_');
    Some(match expected {
        "i64" => "int64",
        "i32" => "int32",
        "i16" => "int16",
        "i8" => "int8",
        "u64" => "uint64",
        "u32" => "uint32",
        "u16" => "uint16",
        "u8" => "uint8",
        "f64" => "float64",
        "f32" => "float32",
        "string" | "str" => "string",
        "bool" => "bool",
        "sequence" => "array",
        "map" => "object",
        other => other,
    })
}

fn byte_offset(body: &[u8], line: usize, column: usize) -> usize {
    let mut offset = 0;
    for _ in 1..line {
        match body[offset..].iter().position(|byte| *byte == b'\n') {
            Some(position) => offset += position + 1,
            None => return body.len(),
        }
    }
    offset + column
}

fn bad_request(message: &str) -> AppError {
    AppError::request(400, "bad_request", message)
}

/// A whole-number query parameter, or a validation error naming it.
pub fn query_int(value: Option<&str>, key: &str, default: i64) -> Result<i64, AppError> {
    match value {
        None | Some("") => Ok(default),
        Some(value) => value.parse().map_err(|_| {
            let mut validation = crate::platform::errors::Validation::new();
            validation.add(key, "must be a whole number");
            validation.finish().expect("a recorded field")
        }),
    }
}

/// Accepts up to 64 letters, digits, dashes and underscores.
pub fn valid_request_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// A fresh request ID: 16 random bytes as hex.
pub fn generate_request_id() -> String {
    use std::fmt::Write as _;

    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).expect("the operating system random source is unavailable");
    let mut id = String::with_capacity(32);
    for byte in bytes {
        write!(id, "{byte:02x}").expect("writing to a string cannot fail");
    }
    id
}

fn quiet(path: &str) -> bool {
    matches!(path, "/healthz" | "/readyz" | "/metrics")
}

async fn apply_request_context(mut request: Request, next: Next, continue_trace: bool) -> Response {
    let sent = request
        .headers()
        .get(REQUEST_ID_HEADER)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    let id = if valid_request_id(sent) {
        sent.to_owned()
    } else {
        generate_request_id()
    };

    let parent = if continue_trace {
        request
            .headers()
            .get("traceparent")
            .and_then(|value| value.to_str().ok())
            .and_then(SpanContext::parse)
    } else {
        None
    };
    let parent_span_id = parent.as_ref().map(|parent| parent.span_id);
    let trace = parent
        .map(|parent| parent.child())
        .unwrap_or_else(|| SpanContext::new(telemetry::should_sample()));

    let method = request.method().as_str().to_owned();
    let path = request.uri().path().to_owned();
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map(|matched| matched.as_str().to_owned());
    let span_name = match &route {
        Some(route) => format!("{method} {route}"),
        None => format!("{method} {path}"),
    };
    let mut telemetry_span =
        telemetry::Span::start(span_name, SpanKind::Server, &trace, parent_span_id)
            .attribute("http.request.method", method)
            .attribute("url.path", path);
    if let Some(route) = &route {
        telemetry_span.set_attribute("http.route", route.clone());
    }

    request.extensions_mut().insert(RequestId(id.clone()));
    request.extensions_mut().insert(TraceContext(trace.clone()));

    let context = RequestContext {
        request_id: id.clone(),
        trace: Some(trace.clone()),
        parent_span_id,
        peer: String::new(),
    };
    let span = tracing::info_span!(
        "request",
        request_id = %id,
        trace_id = %trace.trace_id_hex(),
        span_id = %trace.span_id_hex()
    );
    let mut response = request_context::scope(context, next.run(request).instrument(span)).await;
    let status = response.status().as_u16();
    telemetry_span.set_attribute("http.response.status_code", status.to_string());
    if status >= 500 {
        telemetry_span.set_status(SpanStatus::Error(format!("HTTP {status}")));
    } else {
        telemetry_span.set_status(SpanStatus::Ok);
    }
    telemetry_span.finish();
    response.headers_mut().remove(REQUEST_ID_HEADER);
    if let Ok(value) = HeaderValue::from_str(&id) {
        response.headers_mut().insert(REQUEST_ID_HEADER, value);
    }
    response
}

/// Gives every request a validated ID and trace context, puts both in the
/// request context, and echoes the ID back in `X-Request-ID`. Incoming trace
/// context is continued.
pub async fn request_context(request: Request, next: Next) -> Response {
    apply_request_context(request, next, true).await
}

/// Like [`request_context`], for a public edge: the caller's trace context is
/// never continued, only a fresh trace is started.
pub async fn edge_request_context(request: Request, next: Next) -> Response {
    apply_request_context(request, next, false).await
}

/// Logs one line per non-quiet request when it completes. Server errors are
/// logged as errors.
pub async fn access_log(request: Request, next: Next) -> Response {
    if quiet(request.uri().path()) {
        return next.run(request).await;
    }
    let method = request.method().as_str().to_owned();
    let path = request.uri().path().to_owned();
    let started = Instant::now();
    let response = next.run(request).await;
    let status = response.status().as_u16();
    let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let request_id = request_context::request_id();
    let trace_id = request_context::trace_id_hex();
    if status >= 500 {
        tracing::error!(
            %method,
            %path,
            status,
            duration_ms,
            request_id = %request_id,
            trace_id = %trace_id,
            "request"
        );
    } else {
        tracing::info!(
            %method,
            %path,
            status,
            duration_ms,
            request_id = %request_id,
            trace_id = %trace_id,
            "request"
        );
    }
    response
}

/// Turns a panic in a handler into a 500 JSON error, and logs it.
pub async fn recover(request: Request, next: Next) -> Response {
    match AssertUnwindSafe(next.run(request)).catch_unwind().await {
        Ok(response) => response,
        Err(payload) => {
            let message = payload
                .downcast_ref::<&str>()
                .map(|text| (*text).to_owned())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown panic".to_owned());
            tracing::error!(
                panic = %message,
                request_id = %request_context::request_id(),
                trace_id = %request_context::trace_id_hex(),
                "panic recovered"
            );
            error_response(
                &AppError::internal(std::io::Error::other("panic recovered")),
                None,
            )
        }
    }
}

/// The JSON 404 every service sends for an unknown route.
pub async fn not_found() -> Response {
    error_response(&AppError::not_found().context("route"), None)
}

/// Adds request IDs, trace context, access logging, panic recovery, and a JSON
/// 404 fallback to a service router. Metrics go outside this, so they also
/// observe panics and 404s.
pub fn observability(router: Router) -> Router {
    router.fallback(not_found).layer(
        ServiceBuilder::new()
            .layer(from_fn(request_context))
            .layer(from_fn(access_log))
            .layer(from_fn(recover)),
    )
}

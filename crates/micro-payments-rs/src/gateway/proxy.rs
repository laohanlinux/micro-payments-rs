//! Reverse proxying requests to the services behind the gateway.

use std::{sync::Arc, time::Duration};

use axum::{
    body::{Body, to_bytes},
    extract::{ConnectInfo, Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header},
    response::Response,
};
use reqwest::Url;

use crate::{
    gateway::errors::{upstream_timeout, upstream_unavailable},
    platform::{
        http::{TraceContext, error_response},
        micro, request_context,
        telemetry::{self, SpanContext, SpanKind, SpanStatus},
    },
};

pub use crate::platform::http::RequestId;

const HOP_BY_HOP: [&str; 8] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

#[derive(Clone)]
pub struct Proxy {
    target: Option<Url>,
    registry: Option<(Arc<dyn rust_micro::registry::Registry>, String)>,
    client: reqwest::Client,
}

impl Proxy {
    pub fn new(target: Option<Url>) -> Self {
        Self::with_header_timeout(target, Duration::from_secs(10))
    }

    pub fn with_header_timeout(target: Option<Url>, header_timeout: Duration) -> Self {
        Self {
            target,
            registry: None,
            client: proxy_client(header_timeout),
        }
    }

    pub fn with_registry(
        registry: Arc<dyn rust_micro::registry::Registry>,
        service: impl Into<String>,
        fallback: Option<Url>,
        header_timeout: Duration,
    ) -> Self {
        Self {
            target: fallback,
            registry: Some((registry, service.into())),
            client: proxy_client(header_timeout),
        }
    }

    pub async fn forward(&self, request: Request) -> Response {
        let base = match &self.registry {
            Some((registry, service)) => {
                micro::resolve_http_base(registry.as_ref(), service, self.target.as_ref()).await
            }
            None => self
                .target
                .as_ref()
                .map(|target| target.as_str().trim_end_matches('/').to_owned()),
        };
        let Some(base) = base else {
            return error_response(&upstream_unavailable(), None);
        };
        let target = match Url::parse(&base) {
            Ok(target) => target,
            Err(error) => {
                tracing::warn!(%error, %base, "invalid upstream URL");
                return error_response(&upstream_unavailable(), None);
            }
        };
        let (parts, body) = request.into_parts();
        let bytes = match to_bytes(body, usize::MAX).await {
            Ok(bytes) => bytes,
            Err(_) => {
                return error_response(
                    &crate::platform::errors::AppError::request(
                        400,
                        "bad_request",
                        "could not read request body",
                    ),
                    None,
                );
            }
        };
        let path_and_query = parts
            .uri
            .path_and_query()
            .map(|value| value.as_str())
            .unwrap_or("/");
        let joined = format!("{}{path_and_query}", target.as_str().trim_end_matches('/'));
        let url = Url::parse(&joined).unwrap_or_else(|_| target.clone());

        let original_host = parts
            .headers
            .get(header::HOST)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .to_owned();
        let remote = remote_ip_from_parts(&parts.extensions);
        let request_id = parts
            .extensions
            .get::<RequestId>()
            .map(|id| id.0.clone())
            .unwrap_or_default();

        let mut headers = HeaderMap::new();
        for (name, value) in &parts.headers {
            let lower = name.as_str();
            if lower == "host"
                || lower == "content-length"
                || lower == "x-request-id"
                || lower == "x-forwarded-for"
                || lower == "x-forwarded-host"
                || lower == "x-forwarded-proto"
                || HOP_BY_HOP.contains(&lower)
            {
                continue;
            }
            headers.append(name.clone(), value.clone());
        }
        if !remote.is_empty()
            && let Ok(value) = HeaderValue::from_str(&remote)
        {
            headers.insert(HeaderName::from_static("x-forwarded-for"), value);
        }
        if !original_host.is_empty()
            && let Ok(value) = HeaderValue::from_str(&original_host)
        {
            headers.insert(HeaderName::from_static("x-forwarded-host"), value);
        }
        let scheme = parts.uri.scheme_str().unwrap_or("http");
        if let Ok(value) = HeaderValue::from_str(scheme) {
            headers.insert(HeaderName::from_static("x-forwarded-proto"), value);
        }
        if !request_id.is_empty()
            && let Ok(value) = HeaderValue::from_str(&request_id)
        {
            headers.insert(HeaderName::from_static("x-request-id"), value);
        }
        let parent_trace = parts
            .extensions
            .get::<TraceContext>()
            .map(|trace| trace.0.clone())
            .or_else(request_context::trace);
        let client_trace = parent_trace
            .as_ref()
            .map(|trace| trace.child())
            .unwrap_or_else(|| SpanContext::new(telemetry::should_sample()));
        let mut telemetry_span = telemetry::Span::start(
            format!("{} {path_and_query}", parts.method),
            SpanKind::Client,
            &client_trace,
            parent_trace.as_ref().map(|trace| trace.span_id),
        )
        .attribute("http.request.method", parts.method.as_str().to_owned())
        .attribute("url.path", parts.uri.path().to_owned())
        .attribute(
            "server.address",
            target.host_str().unwrap_or_default().to_owned(),
        );
        if let Ok(value) = HeaderValue::from_str(&client_trace.traceparent()) {
            headers.insert(HeaderName::from_static("traceparent"), value);
        }

        let method = Method::from_bytes(parts.method.as_str().as_bytes()).unwrap_or(Method::GET);
        let response = self
            .client
            .request(method, url)
            .headers(headers)
            .body(bytes)
            .send()
            .await;
        let response = match response {
            Ok(response) => response,
            Err(error) => {
                telemetry_span.set_attribute("error", error.to_string());
                telemetry_span.set_status(SpanStatus::Error(error.to_string()));
                telemetry_span.finish();
                if error.is_timeout() {
                    return error_response(&upstream_timeout(), None);
                }
                tracing::warn!(%error, "upstream unavailable");
                return error_response(&upstream_unavailable(), None);
            }
        };
        let status = StatusCode::from_u16(response.status().as_u16())
            .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        telemetry_span.set_attribute("http.response.status_code", status.as_u16().to_string());
        let mut response_headers = HeaderMap::new();
        for (name, value) in response.headers() {
            let lower = name.as_str();
            if lower == "content-length" || lower == "x-request-id" || HOP_BY_HOP.contains(&lower) {
                continue;
            }
            response_headers.append(name.clone(), value.clone());
        }
        let bytes = match response.bytes().await {
            Ok(bytes) => bytes,
            Err(error) => {
                telemetry_span.set_attribute("error", error.to_string());
                telemetry_span.set_status(SpanStatus::Error(error.to_string()));
                telemetry_span.finish();
                if error.is_timeout() {
                    return error_response(&upstream_timeout(), None);
                }
                tracing::warn!(%error, "upstream body unavailable");
                return error_response(&upstream_unavailable(), None);
            }
        };
        if status.is_server_error() {
            telemetry_span.set_status(SpanStatus::Error(format!("HTTP {}", status.as_u16())));
        } else {
            telemetry_span.set_status(SpanStatus::Ok);
        }
        telemetry_span.finish();
        let mut response = Response::builder()
            .status(status)
            .body(Body::from(bytes))
            .expect("a valid response");
        *response.headers_mut() = response_headers;
        response
    }
}

fn remote_ip_from_parts(extensions: &axum::http::Extensions) -> String {
    extensions
        .get::<ConnectInfo<std::net::SocketAddr>>()
        .map(|info| info.0.ip().to_string())
        .unwrap_or_default()
}

pub async fn handler(State(proxy): State<std::sync::Arc<Proxy>>, request: Request) -> Response {
    proxy.forward(request).await
}

fn proxy_client(header_timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(header_timeout)
        .connect_timeout(Duration::from_secs(2))
        .pool_max_idle_per_host(100)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("the proxy client configuration is valid")
}

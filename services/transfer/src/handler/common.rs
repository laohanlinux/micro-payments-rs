//! Shared request handling for the transfer gRPC handler.

use std::future::Future;

use prost_types::Timestamp;
use rust_micro::Context;
use tracing::Instrument as _;

use payments_shared::platform::{
    authn::{self, Verifier},
    errors::AppError,
    http::{generate_request_id, valid_request_id},
    idempotency,
    request_context::{self, RequestContext},
    rpc,
    telemetry::{self, SpanContext, SpanKind, SpanStatus},
};

pub(crate) use super::pb;

pub(crate) fn caller(ctx: &Context, verifier: &Verifier) -> Result<authn::User, AppError> {
    let value = ctx.value("authorization").unwrap_or("");
    let token = authn::bearer(value);
    if token.is_empty() {
        return Err(authn::missing_token());
    }
    verifier.verify(token)
}

pub(crate) fn timestamp(value: chrono::DateTime<chrono::Utc>) -> Timestamp {
    Timestamp {
        seconds: value.timestamp(),
        nanos: value.timestamp_subsec_nanos() as i32,
    }
}

pub(crate) fn context_from(ctx: &Context) -> RequestContext {
    let sent = ctx.value("x-request-id").unwrap_or("");
    let request_id = if valid_request_id(sent) {
        sent.to_owned()
    } else if !ctx.id().is_empty() {
        ctx.id().to_owned()
    } else {
        generate_request_id()
    };
    let parent = ctx
        .value("traceparent")
        .and_then(SpanContext::parse)
        .or_else(|| {
            let trace_id = ctx.value("Micro-Trace-Id")?;
            let span_id = ctx.value("Micro-Span-Id")?;
            SpanContext::parse(&format!("00-{trace_id}-{span_id}-01"))
        });
    let peer = ctx.value("peer").unwrap_or("").to_owned();
    request_context::from_trace(parent, request_id, peer)
}

pub(crate) async fn scoped<T, F>(ctx: &Context, method: &str, future: F) -> Result<T, AppError>
where
    F: Future<Output = Result<T, AppError>>,
{
    let context = context_from(ctx);
    ctx.set_response_value("x-request-id", context.request_id.clone());
    let trace = context
        .trace
        .clone()
        .unwrap_or_else(|| SpanContext::new(telemetry::should_sample()));
    let mut telemetry_span =
        telemetry::Span::start(method, SpanKind::Server, &trace, context.parent_span_id)
            .attribute("rpc.system", "grpc")
            .attribute("rpc.method", method.to_owned());
    if !context.peer.is_empty() {
        telemetry_span.set_attribute("peer.service", context.peer.clone());
    }
    let trace_id = trace.trace_id_hex();
    let span = tracing::info_span!(
        "rpc",
        request_id = %context.request_id,
        trace_id = %trace_id
    );
    let result = request_context::scope(context, future.instrument(span)).await;
    match &result {
        Ok(_) => telemetry_span.set_status(SpanStatus::Ok),
        Err(error) => {
            telemetry_span.set_attribute("rpc.grpc.status_code", error.status().to_string());
            telemetry_span.set_status(SpanStatus::Error(error.to_string()));
        }
    }
    telemetry_span.finish();
    result
}

pub(crate) fn finish<T>(result: Result<T, AppError>) -> rust_micro::Result<T>
where
    T: rpc::HasResult + Default,
{
    rpc::finish(result, "transfer")
}

pub(crate) fn replayed(ctx: &Context, replayed: bool) {
    if replayed {
        ctx.set_response_value(idempotency::REPLAYED_HEADER, "true");
    }
}

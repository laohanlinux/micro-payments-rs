//! Shared request handling for the wallet gRPC handlers.

use std::future::Future;

use prost_types::Timestamp;
use rust_micro::Context;
use tracing::Instrument as _;
use uuid::Uuid;

use micro_payments_rs::platform::{
    authn::{self, Verifier},
    errors::{AppError, Validation},
    http::{generate_request_id, valid_request_id},
    idempotency, micro,
    request_context::{self, RequestContext},
    telemetry::{self, SpanContext, SpanKind, SpanStatus},
};

use crate::domain::model::Money;

pub(crate) use super::pb;

pub(crate) fn micro(error: AppError) -> rust_micro::Error {
    micro::app_error(error, "wallet")
}

pub(crate) fn caller(ctx: &Context, verifier: &Verifier) -> Result<Uuid, rust_micro::Error> {
    let value = ctx.value("authorization").unwrap_or("");
    let token = authn::bearer(value);
    if token.is_empty() {
        return Err(micro(authn::missing_token()));
    }
    verifier.verify(token).map(|user| user.id).map_err(micro)
}

pub(crate) fn parse_id(field: &str, value: &str) -> Result<Uuid, rust_micro::Error> {
    Uuid::parse_str(value).map_err(|_| {
        let mut validation = Validation::new();
        validation.add(field, "must be a UUID");
        micro(validation.finish().expect("a recorded field"))
    })
}

pub(crate) fn timestamp(value: chrono::DateTime<chrono::Utc>) -> Timestamp {
    Timestamp {
        seconds: value.timestamp(),
        nanos: value.timestamp_subsec_nanos() as i32,
    }
}

pub(crate) fn money_pb(money: &Money) -> pb::Money {
    pb::Money {
        amount_minor: money.amount,
        currency: money.currency.clone(),
    }
}

pub(crate) fn from_money(money: Option<&pb::Money>) -> Money {
    match money {
        Some(money) => Money {
            amount: money.amount_minor,
            currency: money.currency.clone(),
        },
        None => Money {
            amount: 0,
            currency: String::new(),
        },
    }
}

pub(crate) fn decode_response<T: prost::Message + Default>(
    body: &[u8],
) -> Result<T, rust_micro::Error> {
    T::decode(body)
        .map_err(|error| rust_micro::Error::internal_server_error("wallet", error.to_string()))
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

pub(crate) async fn scoped<T, F>(ctx: &Context, method: &str, future: F) -> rust_micro::Result<T>
where
    F: Future<Output = rust_micro::Result<T>>,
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
            telemetry_span.set_attribute("rpc.grpc.status_code", error.code.to_string());
            telemetry_span.set_status(SpanStatus::Error(error.detail.clone()));
        }
    }
    telemetry_span.finish();
    result
}

pub(crate) fn replayed(ctx: &Context, replayed: bool) {
    if replayed {
        ctx.set_response_value(idempotency::REPLAYED_HEADER, "true");
    }
}
